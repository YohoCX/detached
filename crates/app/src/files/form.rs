//! A file its plugin gives as cards: what each holds, what fills it, and Send.

mod card;
mod fill;
mod side;
mod variables;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use detached_core::plugins::files::ReadResult;
use detached_core::plugins::files::VariableState::{Missing, Value};
use gpui_kit::{
    AnyElement, App, Axis, Bounds, Context, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Point, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
};
use kit::TestSupportExt;
use kit::Tone;
use kit::basis::{column, row, scroll, small, walks};
use kit::controls::{Select, Spot, select};
use kit::fmt::count;
use kit::tokens::{prose, space};

use super::result::Last;
use crate::keymap;

pub(super) use fill::{Fill, FillEvent, Filled};
pub(super) use side::variables;
pub(super) use variables::{is_known, missing_for, named};

pub(super) enum FormEvent {
    /// Runs the mark on a line; what it lacks is asked for at the point.
    Send(u32, Point<Pixels>),
    Stop,
    /// Shows the last result of the mark on a line.
    Show(u32),
    Pick(String),
    /// A variable was pressed.
    Ask(String, Bounds<Pixels>),
}

struct Running {
    line: u32,
    /// The title of the one that runs before it now.
    first: Option<SharedString>,
    since: Instant,
}

pub(super) struct Form {
    read: Rc<ReadResult>,
    environment: Option<String>,
    environments: Vec<String>,
    /// By the lines of their marks.
    last: HashMap<u32, Last>,
    running: Option<Running>,
    waiting: Option<SharedString>,
    at: usize,
    over: Option<usize>,
    /// Code shown whole, by its card and its number there.
    unfolded: HashSet<(usize, usize)>,
    focus: FocusHandle,
    /// Where the first line of the card `at` stands.
    spot: Spot,
    scroll: ScrollHandle,
    tick: Task<()>,
}

impl EventEmitter<FormEvent> for Form {}

impl Focusable for Form {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Form {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            read: Rc::default(),
            environment: None,
            environments: Vec::new(),
            last: HashMap::new(),
            running: None,
            waiting: None,
            at: 0,
            over: None,
            unfolded: HashSet::new(),
            focus: cx.focus_handle(),
            spot: Spot::default(),
            scroll: ScrollHandle::new(),
            tick: Task::ready(()),
        }
    }

    /// Another file: from its top, with nothing open.
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        *self = Self {
            focus: self.focus.clone(),
            ..Self::new(cx)
        };
        cx.notify();
    }

    pub(super) fn set_read(&mut self, read: Rc<ReadResult>, cx: &mut Context<Self>) {
        self.at = self.at.min(read.cards.len().saturating_sub(1));
        self.read = read;
        cx.notify();
    }

    /// Goes to the card a line of the text is in.
    pub(super) fn show_line(&mut self, line: u32, cx: &mut Context<Self>) {
        let over = self.read.cards.iter().rposition(|card| card.line <= line);
        self.at = over.unwrap_or(0);
        self.scroll
            .scroll_to_item(if self.at == 0 { 0 } else { self.at + 1 });
        cx.notify();
    }

    pub(super) fn set_environments(
        &mut self,
        picked: Option<String>,
        all: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        (self.environment, self.environments) = (picked, all);
        cx.notify();
    }

    pub(super) fn set_last(&mut self, last: HashMap<u32, Last>, cx: &mut Context<Self>) {
        self.last = last;
        cx.notify();
    }

    /// The card at `line` is busy, now with the one named `first` when that runs before it.
    pub(super) fn run(&mut self, line: u32, first: Option<SharedString>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let since = self.running.take().map_or(now, |running| running.since);
        self.running = Some(Running { line, first, since });
        self.tick = cx.spawn(async move |form, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if form.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        cx.notify();
    }

    pub(super) fn wait(&mut self, question: Option<String>, cx: &mut Context<Self>) {
        let question = question.map(Into::into);
        if self.waiting != question {
            self.waiting = question;
            cx.notify();
        }
    }

    pub(super) fn rest(&mut self, cx: &mut Context<Self>) {
        self.running = None;
        self.waiting = None;
        self.tick = Task::ready(());
        cx.notify();
    }

    pub(super) fn has_cards(&self) -> bool {
        !self.read.cards.is_empty()
    }

    pub(super) fn has_variables(&self) -> bool {
        !self.read.variables.is_empty()
    }

    /// The line of the card the keyboard is at.
    pub(super) fn line(&self) -> Option<u32> {
        self.read.cards.get(self.at).map(|card| card.line)
    }

    pub(super) fn place(&self) -> Bounds<Pixels> {
        self.spot.get()
    }

    fn point(&mut self, over: Option<usize>, cx: &mut Context<Self>) {
        self.over = over;
        cx.notify();
    }

    fn fold(&mut self, card: usize, n: usize, cx: &mut Context<Self>) {
        let key = (card, n);
        if !self.unfolded.remove(&key) {
            self.unfolded.insert(key);
        }
        cx.notify();
    }

    fn go(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.at = to;
        self.focus.focus(window, cx);
        // The line over the cards is the first.
        self.scroll.scroll_to_item(to + 1);
        cx.notify();
    }

    /// Asks once for an environment when what lacks a value may have it there.
    fn needs_environment(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing = self.read.variables.iter().filter(|v| v.state == Missing);
        let missing = missing.count();
        if self.environment.is_some() || self.environments.is_empty() || missing == 0 {
            return None;
        }
        let variables = count(missing, "variable", "variables");
        let words = format!("Choose an environment to fill in {variables}");
        let form = cx.weak_entity();
        let pick = environments(
            "plugin.form.env",
            &self.environments,
            move |name, window, cx| {
                form.update(cx, |form, cx| {
                    form.focus.focus(window, cx);
                    cx.emit(FormEvent::Pick(name));
                })
                .ok();
            },
        );
        let line = row()
            .id("plugin.form.needs")
            .test_support()
            .aria_label(words.clone())
            .max_w(prose::width())
            .pb(space::MD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(small(words).tone(Tone::Waits).wraps()),
            )
            .child(div().flex_none().child(pick));
        Some(line.into_any_element())
    }
}

fn environments(
    id: &'static str,
    all: &[String],
    pick: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Select {
    let names = all.to_vec();
    select(id, "Environment", all.to_vec()).on_pick(move |ix, window, cx| {
        if let Some(name) = names.get(ix) {
            pick(name.clone(), window, cx);
        }
    })
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let here = self.focus.contains_focused(window, cx);
        let lit = self.over.or(here.then_some(self.at));
        let cards = (0..self.read.cards.len()).map(|ix| {
            div()
                .max_w(prose::width())
                .pb(space::CARD)
                .child(self.card(ix, lit == Some(ix), window, cx))
                .into_any_element()
        });
        let cards: Vec<_> = cards.collect();
        let top = div().children(self.needs_environment(cx));
        let body = scroll("plugin.form.cards", top)
            .track(&self.scroll)
            .children(cards);
        let (form, focus) = (cx.weak_entity(), self.focus.clone());
        let walk = walks(
            column().size_full().min_h_0(),
            Axis::Vertical,
            self.at,
            self.read.cards.len(),
            move |to, window, cx| {
                form.update(cx, |form, cx| form.go(to, window, cx)).ok();
            },
        );
        // Not `on_escape`: an open menu takes its Escape first.
        let walk = walk.on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" && !focus.is_focused(window) {
                focus.focus(window, cx);
                cx.stop_propagation();
            }
        });
        // Inside what the arrows walk: they reach only what is around the keyboard.
        let body = div()
            .id("plugin.form")
            .test_support()
            .track_focus(&self.focus)
            .key_context(keymap::MARKED)
            .size_full()
            .min_h_0()
            .px(space::LG)
            .pt(space::SM)
            .child(body);
        walk.child(body)
    }
}
