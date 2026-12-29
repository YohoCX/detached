//! Shared card for a waiting ask, used on Home and over a mission's message box.

use std::collections::{BTreeMap, HashMap};

use detached_core::asks::Danger;
use detached_core::backend::{Question, Tool};
use detached_core::said::Rule;
use detached_core::sessions::MAIN;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div,
};
use kernel::calls::AskAnswer;
use kernel::session::{Answer, Item, Session};
use kernel::waiting::{Entry, Kind as Waits, Waiting};
use kernel::workset::tasks;
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::{Button, FieldEvent, FieldState, button, field, tip};
use kit::patterns::{Ask, ask, choice};
use kit::tokens::{height, space};

use super::super::ChatView;
use super::super::format::{COUNCIL_BLOCKED, ask_diff_in, ask_input, diff_text, tool_title_in};
use super::kinds::Kind;
use super::shown;
use crate::chat::SessionChat;
use crate::util::{self, Chosen};

/// The lines of a change that show; the chat has the rest.
const LINES: usize = 12;

/// The answers to one question before they are sent.
#[derive(Default)]
struct Picked {
    options: Vec<usize>,
    own: Option<(Entity<FieldState>, Subscription)>,
    typing: bool,
}

impl Picked {
    fn invalid(&self, question: &Question, cx: &App) -> Option<&'static str> {
        let (field, _) = self.own.as_ref()?;
        let value = field.read(cx).value();
        let trimmed = value.trim();
        (!trimmed.is_empty())
            .then(|| question.kind.invalid(trimmed))
            .flatten()
    }

    fn words(&self, question: &Question, cx: &App) -> Option<String> {
        let own = self.own.as_ref();
        let own = own.map(|(field, _)| field.read(cx).value().trim().to_owned());
        let picked = self.options.iter().filter_map(|&o| question.options.get(o));
        let words: Vec<_> = picked
            .map(|o| o.label.clone())
            .chain(own.filter(|own| !own.is_empty()))
            .collect();
        let value = (!words.is_empty()).then(|| words.join(", "))?;
        question.kind.invalid(&value).is_none().then_some(value)
    }
}

/// Unsent question answers held by a view while asks wait.
pub(crate) struct AskPicks {
    asks: HashMap<String, Vec<Picked>>,
    /// Has the keyboard after an answer.
    focus: FocusHandle,
    /// One card at a time shows here, and digits pick its options.
    pub(crate) digits: bool,
}

impl AskPicks {
    pub(crate) fn new(focus: FocusHandle, digits: bool) -> Self {
        Self {
            asks: HashMap::new(),
            focus,
            digits,
        }
    }

    pub(crate) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(crate) fn retain_waiting(&mut self, cx: &App) {
        self.asks.retain(|id, _| Waiting::get(cx).ask(id).is_some());
    }

    /// Leaves a focused own-words field without discarding its text; false when none had focus.
    pub(crate) fn leave_field(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let mut left = false;
        for picks in self.asks.values_mut() {
            for picked in picks {
                let focused = picked.typing
                    || picked.own.as_ref().is_some_and(|(field, _)| {
                        field
                            .read(cx)
                            .presentation()
                            .focus_handle()
                            .is_focused(window)
                    });
                if focused {
                    picked.typing = false;
                    left = true;
                }
            }
        }
        if left {
            window.focus(&self.focus, cx);
        }
        left
    }

    fn picked(&mut self, ask: &str, q: usize) -> &mut Picked {
        let picks = self.asks.entry(ask.to_owned()).or_default();
        if picks.len() <= q {
            picks.resize_with(q + 1, Picked::default);
        }
        &mut picks[q]
    }

    fn toggle(&mut self, ask: &str, q: usize, o: usize, many: bool) {
        let picked = self.picked(ask, q);
        match picked.options.iter().position(|x| *x == o) {
            Some(at) if many => _ = picked.options.remove(at),
            _ if many => picked.options.push(o),
            _ => (picked.options, picked.own, picked.typing) = (vec![o], None, false),
        }
    }

    fn own_words<V: 'static>(
        &mut self,
        ask: &str,
        at: (usize, bool),
        get: fn(&mut V) -> &mut Self,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let (q, many) = at;
        let picked = self.picked(ask, q);
        if many && picked.own.is_some() {
            (picked.own, picked.typing) = (None, false);
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        if !many {
            picked.options.clear();
        }
        let id = ask.to_owned();
        let (text, _) = picked.own.get_or_insert_with(|| {
            let text = cx.new(|cx| FieldState::new(window, cx).placeholder("Your answer"));
            let typed = cx.subscribe_in(
                &text,
                window,
                move |this: &mut V, _, event, window, cx| match event {
                    FieldEvent::Focus | FieldEvent::Blur => {
                        let typing = matches!(event, FieldEvent::Focus);
                        if let Some(p) = get(this).asks.get_mut(&id).and_then(|p| p.get_mut(q)) {
                            p.typing = typing;
                        }
                        cx.notify();
                    }
                    FieldEvent::Change => cx.notify(),
                    FieldEvent::PressEnter { .. } => get(this).enter(&id, q, get, window, cx),
                },
            );
            (text, typed)
        });
        let text = text.clone();
        picked.typing = true;
        text.update(cx, |text, cx| text.focus(window, cx));
        cx.notify();
    }

    /// Enter in one's own words sends all answers, or moves on to the next unanswered question.
    fn enter<V: 'static>(
        &mut self,
        ask: &str,
        q: usize,
        get: fn(&mut V) -> &mut Self,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let Some(entry) = Waiting::get(cx).ask(ask).cloned() else {
            return;
        };
        let Waits::Ask { session, .. } = &entry.kind else {
            return;
        };
        let Some(session) = session.upgrade().filter(|_| entry_online(&entry, cx)) else {
            return;
        };
        let Some(questions) = ask_item(session.read(cx), ask).map(|(_, _, q)| q.to_vec()) else {
            return;
        };
        let valid = questions.get(q).is_some_and(|qu| {
            self.asks
                .get(ask)
                .and_then(|p| p.get(q))
                .is_some_and(|p| p.words(qu, cx).is_some() && p.invalid(qu, cx).is_none())
        });
        if !valid {
            return;
        }
        if self.send(&entry, cx) {
            window.focus(&self.focus, cx);
            return;
        }
        let answered = |i: usize| {
            self.asks
                .get(ask)
                .and_then(|p| p.get(i))
                .is_some_and(|p| p.words(&questions[i], cx).is_some())
        };
        let mut rest = (q + 1..questions.len()).chain(0..q);
        let Some(next) = rest.find(|&i| !answered(i)) else {
            return;
        };
        if let Some(p) = self.asks.get_mut(ask).and_then(|p| p.get_mut(q)) {
            p.typing = false;
        }
        let existing = self
            .asks
            .get(ask)
            .and_then(|p| p.get(next))
            .and_then(|p| p.own.as_ref().map(|(text, _)| text.clone()));
        if let Some(text) = existing {
            if let Some(p) = self.asks.get_mut(ask).and_then(|p| p.get_mut(next)) {
                p.typing = true;
            }
            text.update(cx, |text, cx| text.focus(window, cx));
        } else if questions[next].options.is_empty() {
            self.own_words(ask, (next, questions[next].multi), get, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn answers(&self, ask: &str, all: &[Question], cx: &App) -> Option<BTreeMap<String, String>> {
        let picks = self.asks.get(ask)?;
        let answer = |(q, question): (usize, &Question)| {
            let words = picks.get(q)?.words(question, cx)?;
            Some((question.question.clone(), words))
        };
        all.iter().enumerate().map(answer).collect()
    }

    /// The question that digits answer: the first single-choice without an answer, else the sole
    /// multi-choice question, unless words are being typed.
    fn at_hand(&self, ask: &str, questions: &[Question], cx: &App) -> Option<usize> {
        let picks = self.asks.get(ask).map_or(&[][..], Vec::as_slice);
        if !self.digits || picks.iter().any(|p| p.typing) {
            return None;
        }
        let open = |&q: &usize| {
            let picked = picks.get(q);
            picked.and_then(|p| p.words(&questions[q], cx)).is_none()
        };
        let one = (0..questions.len()).find(|q| !questions[*q].multi && open(q));
        let many = || {
            let mut multi = (0..questions.len()).filter(|&q| questions[q].multi);
            let first = multi.next()?;
            multi.next().is_none().then_some(first)
        };
        one.or_else(many)
    }

    /// Picks the option of a digit; the last pick sends the answers when each question has but one.
    pub(crate) fn digit(&mut self, entry: &Entry, event: &KeyDownEvent, cx: &mut App) -> bool {
        let Waits::Ask { id, session, .. } = &entry.kind else {
            return false;
        };
        let Some(session) = session.upgrade().filter(|_| entry_online(entry, cx)) else {
            return false;
        };
        let Some((_, _, questions)) = ask_item(session.read(cx), id) else {
            return false;
        };
        let at = self.at_hand(id, questions, cx).zip(super::digit(event));
        let Some((q, o)) = at.filter(|&(q, o)| o < questions[q].options.len()) else {
            return false;
        };
        let (many, any_many) = (questions[q].multi, questions.iter().any(|q| q.multi));
        self.toggle(id, q, o, many);
        if !any_many {
            self.send(entry, cx);
        }
        true
    }

    /// False while a question has no answer.
    fn send(&self, entry: &Entry, cx: &mut App) -> bool {
        let Waits::Ask { id, session, .. } = &entry.kind else {
            return false;
        };
        let Some(session) = session.upgrade().filter(|_| entry_online(entry, cx)) else {
            return false;
        };
        let answers = ask_item(session.read(cx), id)
            .and_then(|(_, _, questions)| self.answers(id, questions, cx));
        let Some(answers) = answers else {
            return false;
        };
        if session.read(cx).is_mirror() {
            crate::chat::answer(&session, id.clone(), AskAnswer::Questions(answers), cx);
            return true;
        }
        let (run, ask) = (session.clone(), id.clone());
        crate::chat::answer_once(&session, id.clone(), cx, move |cx| {
            Task::ready(run.update(cx, |s, cx| s.answer_questions(&ask, answers, cx)))
        });
        true
    }
}

pub(crate) fn entry_online(entry: &Entry, cx: &App) -> bool {
    entry
        .scope
        .as_ref()
        .is_none_or(|scope| crate::chat::route(scope, cx).is_some_and(|route| route.is_connected()))
}

pub(super) fn ask_item<'a>(
    session: &'a Session,
    id: &str,
) -> Option<(&'a Tool, Option<&'a Rule>, &'a [Question])> {
    session.items.iter().rev().find_map(|item| match item {
        Item::Ask {
            id: ask_id,
            tool,
            answer: Answer::Waiting,
            always,
            questions,
            ..
        } if id == ask_id => Some((tool, always.as_ref(), questions.as_slice())),
        _ => None,
    })
}

fn answer_entry(entry: &Entry, answer: Answer, cx: &mut App) {
    let Waits::Ask { id, session, .. } = &entry.kind else {
        return;
    };
    let Some(session) = session.upgrade() else {
        return;
    };
    let run = session.read(cx);
    let Some((tool, rule, _)) = ask_item(run, id) else {
        return;
    };
    let said = Kind::of(tool, &[]).answers(tool);
    let has_rule = rule.is_some() || run.ask_rule(id).is_some();
    if said.yes.is_none() && answer != Answer::Rejected
        || answer == Answer::Always && (said.always.is_none() || !has_rule)
    {
        return;
    }
    if run.is_mirror() {
        return crate::chat::answer(&session, id.clone(), AskAnswer::Permission(answer), cx);
    }
    let council = tool.kind.as_deref() == Some(kernel::council::launch::KIND);
    let (run, ask) = (session.clone(), id.clone());
    crate::chat::answer_once(&session, id.clone(), cx, move |cx| {
        let result = run.update(cx, |s, cx| s.answer(&ask, answer, cx));
        if result.is_ok() && council && answer == Answer::Always {
            kernel::agents::set_council(cx, detached_core::adapters::CouncilStart::Free).detach();
        }
        Task::ready(result)
    });
}

/// Gives `answer`, then the keyboard back to where the next one is given.
fn answers(button: Button, entry: &Entry, answer: Answer, picks: &AskPicks) -> Button {
    let (entry, focus) = (entry.clone(), picks.focus.clone());
    button.on_click(move |_, window, cx| {
        answer_entry(&entry, answer, cx);
        window.focus(&focus, cx);
    })
}
/// What is asked, in the words of its card.
pub(super) fn heading(tool: &Tool, danger: Option<&Danger>, questions: &[Question]) -> String {
    match danger.map(|d| &d.title).filter(|t| !t.is_empty()) {
        Some(title) => title.clone(),
        None => Kind::of(tool, questions).title(tool, questions),
    }
}

/// Plain words for what a waiting entry asks.
pub(crate) fn entry_summary(entry: &Entry, cx: &App) -> Option<String> {
    let Waits::Ask { id, session, .. } = &entry.kind else {
        return None;
    };
    let session = session.upgrade()?;
    let run = session.read(cx);
    let (tool, _, questions) = ask_item(run, id)?;
    Some(heading(tool, run.ask_danger(id), questions))
}

/// Who asks: a task by its title, a chat by its topic, or a part of a Council.
fn asker(entry: &Entry, session: &Entity<Session>, cx: &App) -> String {
    let run = session.read(cx);
    let set = run.who.workset.as_ref().map(|(_, set)| set.as_str());
    let task = || {
        let ids = [run.id.as_deref(), Some(run.entry_id())];
        ids.into_iter()
            .flatten()
            .find_map(|id| tasks::title_for(cx, run.workspace(), set?, id))
    };
    let chat = || {
        let chats = crate::chat::chats_of(run.workspace(), set?, cx);
        let has = |c: &&SessionChat| match (&c.worker, &c.tab.chat) {
            (Some(worker), _) => worker == session,
            (None, chat) => (chat.as_ref()).is_some_and(|c| c.read(cx).sessions.contains(session)),
        };
        Some(chats.iter().find(has)?.topic(cx).to_owned())
    };
    let council = || {
        let part = run.who.council.as_ref()?;
        Some(format!("Council · {}", part.participant))
    };
    let name = kernel::session::task_title(cx, session.entity_id())
        .or_else(task)
        .or_else(council)
        .or_else(chat)
        .and_then(|name| Some(name.lines().next()?.trim().to_owned()));
    name.filter(|name| !name.is_empty())
        .unwrap_or_else(|| crate::chat::label_in(run.workspace(), &entry.repo, cx))
}

pub(crate) fn ask_card<V: 'static>(
    slot: (&'static str, usize),
    card_id: SharedString,
    entry: &Entry,
    picks: &AskPicks,
    get: fn(&mut V) -> &mut AskPicks,
    cx: &mut Context<V>,
) -> Option<Ask> {
    let Waits::Ask { id, session, .. } = &entry.kind else {
        return None;
    };
    let session = session.upgrade()?;
    let run = session.read(cx);
    let (tool, rule, questions) = ask_item(run, id)?;
    let danger = run.ask_danger(id);
    let card = ask(card_id, heading(tool, danger, questions)).most(height::line() * shown::LINES);
    let online = entry_online(entry, cx);
    if !questions.is_empty() {
        let questions = questions.to_vec();
        let asked = (id.as_str(), entry, &*questions);
        return Some(question_card(card, slot, asked, online, picks, get, cx));
    }
    let said = Kind::of(tool, questions).answers(tool);
    let always = rule.cloned().or_else(|| run.ask_rule(id).map(Rule::from));
    let listed = danger.map(|d| format!("{}.", d.why));
    let card = match listed.or_else(|| why(tool)) {
        Some(why) => card.why(why),
        None => card,
    };
    let card = match exactly(tool, &entry.repo, online) {
        Some(exactly) => card.exactly(exactly),
        None => card,
    };
    if !online {
        return Some(card.why("Its machine cannot be reached"));
    }
    let (prefix, i) = slot;
    let given = crate::chat::is_answered(session.entity_id(), id, cx);
    let act = |name: &str, label: SharedString, answer| {
        let id = SharedString::from(format!("{prefix}.{name}.{i}"));
        answers(button(id, label).busy(given), entry, answer, picks)
    };
    let yes = said
        .yes
        .map(|(_, yes)| act("allow", yes.into(), Answer::Once).main());
    let always = always
        .filter(|_| said.yes.is_some() && said.always.is_some())
        .map(|rule| {
            let (label, tip) = super::always_words(&rule, danger.is_some());
            act("always", label.into(), Answer::Always).tip(tip)
        });
    let no = act("deny", "Not now".into(), Answer::Rejected).quiet();
    Some(
        yes.into_iter()
            .chain(always)
            .chain([no])
            .fold(card, Ask::answer),
    )
}

fn question_card<V: 'static>(
    mut card: Ask,
    slot: (&'static str, usize),
    asked: (&str, &Entry, &[Question]),
    online: bool,
    picks: &AskPicks,
    get: fn(&mut V) -> &mut AskPicks,
    cx: &mut Context<V>,
) -> Ask {
    let (ask_id, entry, questions) = asked;
    let (prefix, i) = slot;
    let at_hand = picks.at_hand(ask_id, questions, cx).filter(|_| online);
    for (q, question) in questions.iter().enumerate() {
        if questions.len() > 1 {
            let words = small(question.question.clone()).strong().wraps();
            card = card.child(div().px(space::SM).pt(space::SM).child(words));
        }
        let at = (ask_id, q, at_hand == Some(q), online);
        card = card.children(choices(slot, at, question, picks, get, cx));
    }
    if !online {
        return card.why("Its machine cannot be reached");
    }
    let ready = picks.answers(ask_id, questions, cx).is_some();
    let fault = questions
        .iter()
        .enumerate()
        .find_map(|(q, qu)| picks.asks.get(ask_id)?.get(q)?.invalid(qu, cx));
    let given = match &entry.kind {
        Waits::Ask { session, .. } => crate::chat::is_answered(session.entity_id(), ask_id, cx),
        _ => false,
    };
    let answered = entry.clone();
    let send = button(
        SharedString::from(format!("{prefix}.answer.{i}")),
        "Send answer",
    )
    .main()
    .busy(given)
    .grey(fault.or_else(|| (!ready).then_some("Answer every question first")))
    .on_click(cx.listener(move |this, _, window, cx| {
        let picks = get(this);
        if picks.send(&answered, cx) {
            window.focus(&picks.focus, cx);
        }
    }));
    let skip = button(SharedString::from(format!("{prefix}.deny.{i}")), "Skip")
        .quiet()
        .busy(given);
    card.answer(send)
        .answer(answers(skip, entry, Answer::Rejected, picks))
}

fn choices<V: 'static>(
    slot: (&'static str, usize),
    at: (&str, usize, bool, bool),
    question: &Question,
    picks: &AskPicks,
    get: fn(&mut V) -> &mut AskPicks,
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let (prefix, i) = slot;
    let (ask_id, q, digits, online) = at;
    let picked = picks.asks.get(ask_id).and_then(|p| p.get(q));
    let many = question.multi;
    let line = |name: String, label: String, on: bool| {
        let line = choice(SharedString::from(name), label).picked(on);
        if many { line.many() } else { line }
    };
    let mut rows = Vec::new();
    for (o, option) in question.options.iter().enumerate() {
        let on = picked.is_some_and(|p| p.options.contains(&o));
        let row = line(
            format!("{prefix}.option.{i}.{q}.{o}"),
            option.label.clone(),
            on,
        );
        let row = match option.description.is_empty() {
            true => row,
            false => row.note(option.description.clone()),
        };
        let row = if digits && o < 9 {
            row.digit(o + 1)
        } else {
            row
        };
        let row = match online {
            true => {
                let ask = ask_id.to_owned();
                row.on_click(cx.listener(move |this, _, _, cx| {
                    get(this).toggle(&ask, q, o, many);
                    cx.notify();
                }))
            }
            false => row,
        };
        rows.push(row.into_any_element());
    }
    if online {
        let own = picked.and_then(|p| p.own.as_ref());
        let ask = ask_id.to_owned();
        let row = line(
            format!("{prefix}.own.{i}.{q}"),
            "In my own words".into(),
            own.is_some(),
        );
        let row = row.on_click(cx.listener(move |this, _, window, cx| {
            get(this).own_words(&ask, (q, many), get, window, cx);
        }));
        rows.push(row.into_any_element());
        if let Some((text, _)) = own {
            let words = SharedString::from(format!("{prefix}.words.{i}.{q}"));
            let text = field(words, text, "Your answer");
            let fault = picked.and_then(|p| p.invalid(question, cx));
            rows.push(
                column()
                    .gap(space::XS)
                    .px(space::SM)
                    .pt(space::XS)
                    .child(text)
                    .children(fault.map(|why| small(why).tone(Tone::Bad).wraps()))
                    .into_any_element(),
            );
        }
    }
    rows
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

fn exactly(tool: &Tool, repo: &str, online: bool) -> Option<String> {
    let diff = ask_diff_in(tool, Some(repo)).map(|lines| clipped(&diff_text(&lines)));
    let input = || {
        let (text, whole) = ask_input(tool)?;
        let text = if online && tool.kind.as_deref() == Some(kernel::council::launch::KIND) {
            text.strip_suffix(COUNCIL_BLOCKED)
                .map_or(text.as_str(), str::trim_end)
                .to_owned()
        } else {
            text
        };
        Some(if whole { text } else { clipped(&text) })
    };
    let text = diff
        .or_else(input)
        .or_else(|| tool_title_in(tool, Some(repo), None))?;
    Some(text).filter(|text| !text.trim().is_empty())
}

/// What the agent says it is for; a command's card has it as its title.
fn why(tool: &Tool) -> Option<String> {
    if tool.kind.as_deref() == Some(kernel::council::launch::KIND)
        && tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true)
    {
        return Some(COUNCIL_BLOCKED.into());
    }
    if tool.is_command() {
        return None;
    }
    let said = tool.input.as_ref()?["description"].as_str()?.trim();
    (!said.is_empty()).then(|| util::clip(said, 240))
}

impl ChatView {
    /// The asks of the mission's other agents, one at a time over the message box.
    pub(in crate::chat::view) fn waiting_card(
        &mut self,
        most: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Ask> {
        let chat = self.session.read(cx);
        if chat.current().is_some_and(|s| s.read(cx).is_worker()) {
            return None;
        }
        let (workspace, mission) = chat.owner().filter(|(_, id)| *id != MAIN)?;
        let mut asks = vec![];
        for entry in kernel::waiting::asks_in(workspace, mission, cx) {
            let Waits::Ask { id, session, .. } = &entry.kind else {
                continue;
            };
            let Some(session) = session.upgrade().filter(|s| !chat.sessions.contains(s)) else {
                continue;
            };
            if ask_item(session.read(cx), id).is_some() {
                asks.push((id.clone(), session, entry.clone()));
            }
        }
        let at = self
            .waiting_ask
            .find_or_next(asks.iter().map(|(id, ..)| id));
        let (id, session, entry) = asks.get(at)?;
        // One that comes later does not take its place under the pointer.
        self.waiting_ask = Chosen { id: id.clone(), at };
        let who = asker(entry, session, cx);
        let slot = ("chat.waiting", 0);
        let picks = &self.waiting_picks;
        let card = ask_card(
            slot,
            slot.0.into(),
            entry,
            picks,
            |v| &mut v.waiting_picks,
            cx,
        )?;
        let who = div()
            .id("chat.waiting.who")
            .min_w_0()
            .w_full()
            .tooltip(tip(who.clone()))
            .child(small(who).dim());
        let card = card.most(most).part(who);
        if asks.len() == 1 {
            return Some(card);
        }
        let next = asks[(at + 1) % asks.len()].0.clone();
        let next = button("chat.waiting.next", "Next")
            .quiet()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.waiting_ask.id.clone_from(&next);
                cx.notify();
            }));
        Some(
            card.aside(format!("{} of {}", at + 1, asks.len()))
                .answer(next),
        )
    }
}
