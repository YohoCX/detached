//! What an agent asks: a card while it waits, one dim line once it is answered.

mod card;
mod kinds;
mod questions;
mod review;
mod shown;

use std::collections::BTreeMap;

use detached_core::asks::Danger;
use detached_core::backend::{Question, Tool};
use detached_core::said::Rule;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::AskAnswer;
use kernel::session::{Answer, Item};
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kit::basis::{column, small, tiny};
use kit::controls::{Button, button, context_menu, field};
use kit::input::{Escape, InputEvent, InputState};
use kit::patterns::{Ask, ask, work};
use kit::tokens::{CHEVRON, height, space};

pub(crate) use card::{AskPicks, ask_card, entry_online, entry_summary};
pub(super) use review::Choice;

use super::format::tool_title_in;
use super::layout::file_menu;
use super::transcript::RowCtx;
use super::{At, ChatView};
use kinds::Kind;

/// The letters of a rule its button says; a longer one is in its tip.
const RULE: usize = 24;

/// Label and tooltip for the "Always" button, shared by the chat and summary cards.
pub(super) fn always_words(rule: &Rule, danger: bool) -> (String, String) {
    // The guard's own rule is what it would do: `deploy`, `drop databases`.
    let (word, tip) = match danger {
        true => ("Always let it", "From now on it may"),
        false => ("Always allow", "From now on allows"),
    };
    let label = match rule.chars().count() > RULE {
        true if matches!(rule, Rule::Exact(_)) => format!("{word} exactly this"),
        true => word.to_owned(),
        false => format!("{word} {rule}"),
    };
    (label, format!("{tip} {rule}, with no question"))
}

/// An ask as it stands in the talk.
#[derive(Clone, Copy)]
pub(super) struct Asked<'a> {
    pub(super) id: &'a str,
    pub(super) tool: &'a Tool,
    pub(super) answer: Answer,
    pub(super) always: Option<&'a Rule>,
    pub(super) questions: &'a [Question],
    danger: Option<&'a Danger>,
    pub(super) by_lead: bool,
    pub(super) reason: Option<&'a str>,
    pub(super) answers: &'a BTreeMap<String, String>,
}

impl<'a> Asked<'a> {
    pub(super) fn of(item: &'a Item) -> Option<Self> {
        match item {
            Item::Ask {
                id,
                tool,
                answer,
                always,
                questions,
                danger,
                by_lead,
                reason,
                answers,
            } => Some(Self {
                id,
                tool,
                answer: *answer,
                always: always.as_ref(),
                questions,
                danger: danger.as_deref(),
                by_lead: *by_lead,
                reason: reason.as_deref(),
                answers,
            }),
            _ => None,
        }
    }

    fn waits(&self) -> bool {
        self.answer == Answer::Waiting
    }
}

/// The option that a digit alone picks.
fn digit(event: &KeyDownEvent) -> Option<usize> {
    let key = &event.keystroke;
    let held = key.modifiers.control || key.modifiers.alt || key.modifiers.platform;
    // On some layouts a digit is typed with Shift.
    let typed = key.key_char.as_ref().unwrap_or(&key.key);
    let n: usize = typed.parse().ok().filter(|_| !held && !event.is_held)?;
    (1..=9).contains(&n).then(|| n - 1)
}

/// What the agent is told to do instead, while it is written.
pub(super) struct Telling {
    ask: String,
    input: Entity<InputState>,
    _sent: Subscription,
}

impl ChatView {
    /// The asks of the chat that wait, in order.
    fn waiting(&self, cx: &App) -> Vec<At> {
        let chat = self.session.read(cx);
        let mut out = vec![];
        for (n, session) in chat.sessions.iter().enumerate() {
            let s = session.read(cx);
            if !s.is_waiting() {
                continue;
            }
            let asks = s.items.iter().enumerate();
            out.extend(asks.filter_map(|(i, it)| Asked::of(it)?.waits().then_some((n, i))));
        }
        out
    }

    pub(super) fn takes_digits(&self, window: &Window, cx: &App) -> bool {
        let input = self.input.read(cx);
        input.value().is_empty() && input.focus_handle(cx).is_focused(window)
    }

    /// Whether the keyboard was left in the field of an ask that waits no more.
    pub(super) fn lost_field(&self, window: &Window, cx: &App) -> bool {
        let focused = |of: &Entity<InputState>| of.read(cx).focus_handle(cx).is_focused(window);
        let telling = self.telling.iter().filter(|t| focused(&t.input));
        let own = self.picked.iter().filter(|(_, choices)| {
            let mut fields = choices.iter().filter_map(|c| c.other.as_ref());
            fields.any(|(input, _)| focused(input))
        });
        let mut asks = telling.map(|t| &t.ask).chain(own.map(|(id, _)| id));
        asks.next().is_some_and(|id| {
            let chat = self.session.read(cx);
            !self.waiting(cx).into_iter().any(|(session, item)| {
                let items = &chat.sessions[session].read(cx).items;
                Asked::of(&items[item]).is_some_and(|asked| asked.id == id)
            })
        })
    }

    /// A digit in the empty message box answers the question on screen.
    pub(super) fn digit(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_digits(window, cx) {
            return;
        }
        let taken = match self.waiting(cx).first() {
            Some(&at) => self.own_digit(at, event, window, cx),
            None => {
                let entry = Waiting::get(cx).ask(&self.waiting_ask.id).cloned();
                entry.is_some_and(|entry| self.waiting_picks.digit(&entry, event, cx))
            }
        };
        if taken {
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
    }

    fn own_digit(
        &mut self,
        (session, item): At,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let chat = self.session.read(cx);
        let run = chat.sessions[session].read(cx);
        let Some(asked) = Asked::of(&run.items[item]) else {
            return false;
        };
        let (id, questions) = (asked.id.to_owned(), asked.questions.to_vec());
        let page = self.page(&id, questions.len());
        let question = questions.get(page);
        let option = digit(event).zip(question);
        let Some((o, multi)) =
            option.and_then(|(o, q)| (o < q.options.len()).then_some((o, q.multi)))
        else {
            return false;
        };
        if !crate::chat::connected(chat, cx) {
            return false;
        }
        self.pick(&id, page, o, multi, cx);
        match self.next_question(&id, &questions, page, cx) {
            _ if multi => {}
            Some(next) => _ = self.pages.insert(id, next),
            None => self.submit_questions(&id, window, cx),
        }
        true
    }

    /// An ask waits, but others wait before it: it is not on screen yet.
    pub(super) fn ask_later(&self, at: At, item: &Item, cx: &App) -> bool {
        let waits = Asked::of(item).is_some_and(|a| a.waits());
        waits && self.waiting(cx).first().is_some_and(|first| *first != at)
    }

    pub(super) fn ask(&self, i: usize, asked: Asked<'_>, ctx: &RowCtx, cx: &App) -> AnyElement {
        let kind = Kind::of(asked.tool, asked.questions);
        let repo = self.session.read(cx).repo.clone();
        let title = tool_title_in(asked.tool, Some(&repo), None).unwrap_or_default();
        let el = match asked.waits() {
            true => self.waiting_ask(i, asked, &kind, &title, ctx, cx),
            false => self.answered_ask(i, asked, &kind, &title, cx),
        };
        let Some(loc) = self.file_of(asked.tool, cx) else {
            return el;
        };
        let local = self.session.read(cx).scope().is_local();
        let focus = ctx.focus.get(&format!("chat.ask.focus.{}", asked.id));
        let el = div()
            .w_full()
            .when_some(focus, |d, focus| d.track_focus(focus))
            .child(el);
        let menu = SharedString::from(format!("chat.ask.file.{}", asked.id));
        context_menu(menu, el, move |_| file_menu(&loc, local))
            .w_full()
            .into_any_element()
    }

    /// Where it would be done, and the folder of that place.
    fn place(&self, asked: Asked<'_>, kind: &Kind, cx: &App) -> Option<(String, String)> {
        let input = asked.tool.input.as_ref();
        let repo = input
            .filter(|_| matches!(kind, Kind::Process | Kind::Forge))
            .and_then(|i| i["repo"].as_str());
        match repo {
            Some(path) => {
                let scope = self.session.read(cx).scope();
                let name = Workspace::get(cx).name_of_in(scope, path);
                Some((name.to_owned(), path.to_owned()))
            }
            None => self.ask_place(cx),
        }
    }

    fn waiting_ask(
        &self,
        i: usize,
        asked: Asked<'_>,
        kind: &Kind,
        title: &str,
        ctx: &RowCtx,
        cx: &App,
    ) -> AnyElement {
        let chat = self.session.read(cx);
        let who = chat.provider.short_name;
        let why = self.place(asked, kind, cx).map(|(place, folder)| {
            div()
                .id(("chat.ask.place", i))
                .test_support()
                .aria_label(place.clone())
                .aria_description(folder.clone())
                .min_w_0()
                .tooltip(kit::controls::tip(folder))
                .child(small(format!("{who} asks, in {place}")).dim().wraps())
        });
        let online = crate::chat::connected(chat, cx);
        let most = match ctx.pane_h > Pixels::ZERO {
            true => ctx.pane_h,
            false => height::line() * shown::LINES,
        };
        let count = self.waiting(cx).len();
        let heading = card::heading(asked.tool, asked.danger, asked.questions);
        let card = ask(("chat.ask", i), heading)
            .most(most)
            .when(count > 1, |a| a.aside(format!("1 of {count}")))
            .when_some(asked.danger, |a, d| a.part(danger(i, d)))
            .when_some(why, Ask::part);
        let card = match kind {
            Kind::Questions => self.questions(card, i, asked, online, cx),
            _ => {
                let parts = self.ask_parts(i, asked, kind, title, cx);
                let card = parts.into_iter().fold(card, Ask::part);
                match online {
                    true => self.permission(card, i, asked, kind, cx),
                    false => card,
                }
            }
        };
        self.row(i, self.ask_words(asked, kind, title, cx))
            .child(card)
            .into_any_element()
    }

    /// All of it in a line, for a screen reader.
    fn ask_words(&self, asked: Asked<'_>, kind: &Kind, title: &str, cx: &App) -> String {
        let detail = match title.is_empty() && *kind != Kind::Questions {
            true => (asked.tool.input.as_ref()).map_or_else(String::new, ToString::to_string),
            false => title.to_owned(),
        };
        let lines = self.ask_lines(asked.tool, kind, cx);
        let lines: String = lines.iter().map(|l| format!(" {l}")).collect();
        let name = kind.name(asked.tool, asked.questions);
        format!("{name}: {detail}{lines} {}", kind.state(asked))
    }

    fn permission(&self, card: Ask, i: usize, asked: Asked<'_>, kind: &Kind, cx: &App) -> Ask {
        let answers = kind.answers(asked.tool);
        let act = |id: &'static str, label: String, answer| {
            let (me, ask) = (self.me.clone(), asked.id.to_owned());
            button((id, i), label).on_click(move |_, window, cx| {
                me.update(cx, |this, cx| {
                    Self::reply(&this.session, &ask, AskAnswer::Permission(answer), cx);
                    this.focus(window, cx);
                })
                .ok();
            })
        };
        let telling = self.telling.as_ref().filter(|t| t.ask == asked.id);
        if let Some(telling) = telling {
            let me = self.me.clone();
            let input = field("chat.ask.telling", &telling.input, "What to do instead");
            let input = div()
                .capture_action(move |_: &Escape, window, cx| {
                    cx.stop_propagation();
                    me.update(cx, |this, cx| this.untell(window, cx)).ok();
                })
                .child(input);
            let blank = telling.input.read(cx).value().trim().is_empty();
            let why = self
                .send_blocked(cx)
                .or_else(|| blank.then_some("Write what to do instead"));
            return card
                .part(input)
                .answer(self.tell_button(i, asked.id, "Send").main().grey(why))
                .answer(self.untell_button(i));
        }
        let yes = answers
            .yes
            .map(|(id, label)| act(id, label.into(), Answer::Once).main());
        let always = asked.always.filter(|_| answers.yes.is_some());
        let always = answers.always.zip(always).map(|(id, rule)| {
            let (label, tip) = always_words(rule, asked.danger.is_some());
            act(id, label, Answer::Always).tip(tip)
        });
        let (id, label) = answers.no;
        let no = act(id, label.into(), Answer::Rejected).quiet();
        let answers = yes.into_iter().chain(always).chain([no]);
        let card = answers.fold(card, Ask::answer);
        card.answer(self.tell_button(i, asked.id, "Tell it what to do").quiet())
    }

    /// Opens the field for what to do instead, and sends what is in it.
    fn tell_button(&self, i: usize, id: &str, label: &'static str) -> Button {
        let (me, id) = (self.me.clone(), id.to_owned());
        button(("chat.ask.tell", i), label).on_click(move |_, window, cx| {
            me.update(cx, |this, cx| match &this.telling {
                Some(telling) if telling.ask == id => this.tell(window, cx),
                _ => this.start_telling(id.clone(), window, cx),
            })
            .ok();
        })
    }

    fn untell_button(&self, i: usize) -> Button {
        let me = self.me.clone();
        button(("chat.ask.untell", i), "Back")
            .quiet()
            .on_click(move |_, window, cx| {
                me.update(cx, |this, cx| this.untell(window, cx)).ok();
            })
    }

    fn untell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.telling = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn start_telling(&mut self, ask: String, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("What should it do instead?"));
        let sent =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.tell(window, cx),
                    _ => {}
                },
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.telling = Some(Telling {
            ask,
            input,
            _sent: sent,
        });
        cx.notify();
    }

    /// Words for an ask that is gone go on in the message box.
    pub(super) fn keep_telling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let runs = &self.session.read(cx).sessions;
        let waits = |ask: &str| {
            runs.iter()
                .any(|s| card::ask_item(s.read(cx), ask).is_some())
        };
        let Some(telling) = self.telling.take_if(|telling| !waits(&telling.ask)) else {
            return;
        };
        let input = telling.input.read(cx);
        let had_focus = input.focus_handle(cx).is_focused(window);
        self.put_back(input.value().trim().into(), window, cx);
        if had_focus {
            self.focus(window, cx);
        }
    }

    /// Says no, and what to do instead at once.
    fn tell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(telling) = &self.telling else { return };
        let text = telling.input.read(cx).value().trim().to_owned();
        if text.is_empty() || self.send_blocked(cx).is_some() {
            return;
        }
        if self.session.read(cx).is_worker(cx) {
            let ask = telling.ask.clone();
            let told = (self.session).update(cx, |chat, cx| chat.refuse(&ask, &text, cx));
            match told {
                Ok(()) => self.untell(window, cx),
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            }
            return;
        }
        let answer = AskAnswer::Permission(Answer::Rejected);
        Self::reply(&self.session, &telling.ask, answer, cx);
        self.give(text, vec![], cx);
        self.untell(window, cx);
    }

    /// One line, which opens to what was asked.
    fn answered_ask(
        &self,
        i: usize,
        asked: Asked<'_>,
        kind: &Kind,
        title: &str,
        cx: &App,
    ) -> AnyElement {
        let open = self.open_resolved_asks.contains(asked.id);
        let (words, what) = kind.answered(asked, title);
        let state = kind.state(asked);
        let (me, id) = (self.me.clone(), asked.id.to_owned());
        let line = work(("chat.ask.toggle", i), words, what)
            .open(open)
            .on_click(move |_, _, cx| {
                me.update(cx, |this, cx| {
                    if !this.open_resolved_asks.remove(&id) {
                        this.open_resolved_asks.insert(id.clone());
                    }
                    cx.notify();
                })
                .ok();
            });
        let details = open.then(|| {
            let place = self.place(asked, kind, cx).map(|(place, _)| {
                let words = match kind {
                    // Who allowed it, when and what came of it.
                    Kind::Process => format!("{place}, {state}"),
                    _ => format!("In {place}"),
                };
                div()
                    .id(("chat.ask.place", i))
                    .test_support()
                    .aria_label(place)
                    .child(tiny(words).faint().wraps())
            });
            let reason = asked
                .reason
                .filter(|why| !why.is_empty())
                .map(|why| small(why.to_owned()).dim().wraps());
            let parts = match kind {
                Kind::Questions => self.answered_questions(asked, cx),
                _ => self.ask_parts(i, asked, kind, title, cx),
            };
            column()
                .pl(CHEVRON + space::XS)
                .pb(space::SM)
                .children(reason)
                .children(place)
                .children(parts)
        });
        self.row(i, self.ask_words(asked, kind, title, cx))
            .child(line)
            .children(details)
            .into_any_element()
    }
}

/// Why it asks in every mode.
fn danger(i: usize, danger: &Danger) -> impl IntoElement {
    let why = format!("{}.", danger.why);
    div()
        .id(("chat.ask.why", i))
        .test_support()
        .aria_label(why.clone())
        .child(small(why).wraps())
}
