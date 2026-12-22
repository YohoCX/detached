//! The mission's tasks: what is done now, what comes next, and a line to add one.

use detached_core::sessions::tasks::{Edit, List, State, Task};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Styled, Subscription,
    Window, div,
};
use kernel::calls::ScopeId;
use kernel::resource::Interest;
use kernel::workset::tasks::{self, Tasks as All};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small, spinner};
use kit::controls::{
    FieldEvent, FieldState, Menu, button, context_menu, dot, field, icon_button, item, menu,
};
use kit::patterns::{ListRow, list_row, section};
use kit::tokens::{ICON_SMALL, space};

use super::Mission;
use super::facts::set;
use crate::{chat, util};

/// Those done before show on a click.
const DONE: usize = 3;

/// What the field is for.
#[derive(Clone, Copy, PartialEq)]
enum Writes {
    Add,
    /// Words for the task's worker, or an answer to what it waits for.
    Tell(u32),
}

pub(super) struct Tasks {
    of: ScopeId,
    all: Interest<All>,
    field: Option<(Writes, Entity<FieldState>, Subscription)>,
    /// Whether every task that is done shows.
    done: bool,
}

fn watch(cx: &mut Context<Mission>) -> Interest<All> {
    let scope = Workspace::get(cx).scope().clone();
    Interest::view(tasks::get(cx, scope), cx)
}

fn edit(edit: Edit, cx: &mut App) {
    let w = Workspace::get(cx);
    let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
    let done = tasks::edit(cx, scope, session, edit);
    super::acts::report(done, cx);
}

impl Tasks {
    pub fn new(cx: &mut Context<Mission>) -> Self {
        Self {
            of: Workspace::get(cx).scope().id().clone(),
            all: watch(cx),
            field: None,
            done: false,
        }
    }

    pub fn follow(&mut self, cx: &mut Context<Mission>) {
        let of = Workspace::get(cx).scope().id().clone();
        if self.of != of {
            *self = Self::new(cx);
        }
    }

    fn list<'a>(&self, cx: &'a App) -> Option<&'a List> {
        let all = self.all.loaded(cx)?.value.as_ref()?;
        all.get(&set(cx)?.id)
    }

    fn write(&mut self, what: Writes, window: &mut Window, cx: &mut Context<Mission>) {
        let hint = match what {
            Writes::Add => "What else is there to do?",
            Writes::Tell(_) => "What should its agent know?",
        };
        let state = cx.new(|cx| FieldState::new(window, cx).placeholder(hint));
        state.update(cx, |field, cx| field.focus(window, cx));
        let events = cx.subscribe_in(
            &state,
            window,
            |this: &mut Mission, _, e, window, cx| match e {
                FieldEvent::PressEnter { .. } => this.tasks.save(window, cx),
                FieldEvent::Blur => this.tasks.leave(cx),
                _ => {}
            },
        );
        self.field = Some((what, state, events));
        cx.notify();
    }

    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Mission>) {
        self.write(Writes::Add, window, cx);
    }

    /// Saves what is written; after a new task the field stays for one more.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Mission>) {
        let Some((what, state, _)) = &self.field else {
            return;
        };
        let words = state.read(cx).value().trim().to_owned();
        if words.is_empty() {
            self.field = None;
            cx.notify();
            return;
        }
        match *what {
            Writes::Add => {
                state.update(cx, |field, cx| field.set_value("", window, cx));
                edit(Edit::add(words, State::Next), cx);
            }
            Writes::Tell(id) => {
                self.field = None;
                edit(Edit::tell(id, words), cx);
            }
        }
        cx.notify();
    }

    fn leave(&mut self, cx: &mut Context<Mission>) {
        let empty = |state: &Entity<FieldState>| state.read(cx).value().trim().is_empty();
        if self
            .field
            .as_ref()
            .is_some_and(|(_, state, _)| empty(state))
        {
            self.field = None;
            cx.notify();
        }
    }

    pub fn group(&self, cx: &Context<Mission>) -> Option<AnyElement> {
        let none = List::default();
        let list = self.list(cx).unwrap_or(&none);
        if list.tasks.is_empty() && list.decided.is_empty() && self.field.is_none() {
            return None;
        }
        let mut open: Vec<_> = list.tasks.iter().filter(|t| !t.done()).collect();
        open.sort_by_key(|t| rank(t.state));
        let done: Vec<_> = list.tasks.iter().filter(|t| t.done()).collect();
        let shown = if self.done {
            done.len()
        } else {
            DONE.min(done.len())
        };
        let hidden = done.len() - shown;
        let rows = open.into_iter().chain(done.into_iter().rev().take(shown));
        let rows = rows.map(|task| self.row(task, list, cx));
        let more = (hidden > 0).then(|| {
            list_row("mission.tasks.done", format!("{hidden} more done"))
                .leading(Icon::Check.size(ICON_SMALL))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tasks.done = true;
                    cx.notify();
                }))
        });
        let plus = icon_button("mission.tasks.add", Icon::Plus, "Add a task")
            .on_click(cx.listener(|this, _, window, cx| this.tasks.add(window, cx)));
        let paused = list.paused;
        let hold = button(
            "mission.tasks.pause",
            if paused { "Go on" } else { "Pause" },
        )
        .quiet()
        .on_click(move |_, _, cx| edit(Edit::pause(!paused), cx));
        let runs = list
            .tasks
            .iter()
            .any(|t| matches!(t.state, State::Now | State::Next));
        let head = row()
            .justify_between()
            .child(section("mission.tasks", "Tasks").action(plus))
            .children((paused || runs).then_some(hold));
        let field = self.field.as_ref().map(|(_, state, _)| {
            div()
                .px(space::SM)
                .py(space::XS)
                .child(field("mission.tasks.field", state, "A task"))
        });
        let decided = (!list.decided.is_empty()).then(|| {
            let rows = list.decided.iter().rev().take(5).enumerate();
            section("mission.decided", "Decided").rows(rows.map(|(i, d)| {
                list_row(("mission.decided", i), d.text.clone()).aside(util::ago(d.at, util::now()))
            }))
        });
        let stopped = (!list.stopped.is_empty() && list.paused).then(|| {
            div()
                .px(space::SM)
                .child(small(list.stopped.clone()).dim().wraps())
        });
        Some(
            column()
                .gap_0()
                .child(head)
                .children(stopped)
                .children(rows)
                .children(more)
                .children(field)
                .children(decided)
                .into_any_element(),
        )
    }

    fn row(&self, task: &Task, list: &List, cx: &Context<Mission>) -> AnyElement {
        let id = task.id;
        let row = line(task, list, cx);
        let row = match &task.by {
            Some(by) => {
                let by = by.clone();
                row.on_click(move |_, _, cx| open_worker(&by, cx))
            }
            None => row,
        };
        let row = match task.state {
            State::Later | State::Next => row.action(
                icon_button("start", Icon::Next, "Start now")
                    .on_click(move |_, _, cx| edit(Edit::start_now(id), cx)),
            ),
            State::Waiting | State::Stuck => row.action(
                icon_button("answer", Icon::Chat, "Answer").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.tasks.write(Writes::Tell(id), window, cx);
                    },
                )),
            ),
            State::Now | State::Done => row,
        };
        let before = neighbour(list, task);
        let state = task.state;
        context_menu(("mission.task.menu", id as usize), row, move |_| {
            acts(id, state, before)
        })
        .into_any_element()
    }
}

/// The task before this one among those that wait to start.
fn neighbour(list: &List, task: &Task) -> Option<u32> {
    let mut same = list.tasks.iter().filter(|t| t.state == task.state);
    let at = same.clone().position(|t| t.id == task.id)?;
    same.nth(at.checked_sub(1)?).map(|t| t.id)
}

fn acts(id: u32, state: State, before: Option<u32>) -> Menu {
    let to = move |id_: &'static str, words: &'static str, to: State| {
        item(id_, words).on_click(move |_, cx| edit(Edit::set_state(id, to), cx))
    };
    let all = menu();
    let all = match state {
        State::Later => all.item(to("next", "Do it next", State::Next)),
        State::Next => all.item(to("later", "Leave it for later", State::Later)),
        State::Done => all.item(to("again", "Not done yet", State::Later)),
        State::Now | State::Waiting | State::Stuck => all,
    };
    let all = match state {
        State::Done => all,
        _ => all.item(to("done", "It is done", State::Done)),
    };
    let all = match before.filter(|_| state != State::Done) {
        Some(before) => all.item(item("up", "Move up").on_click(move |_, cx| {
            edit(Edit::place(id, Some(before)), cx);
        })),
        None => all,
    };
    let drop = item("drop", "Remove").danger();
    all.line()
        .item(drop.on_click(move |_, cx| edit(Edit::drop_task(id), cx)))
}

fn rank(state: State) -> u8 {
    match state {
        State::Waiting => 0,
        State::Stuck => 1,
        State::Now => 2,
        State::Next => 3,
        State::Later => 4,
        State::Done => 5,
    }
}

fn line(task: &Task, list: &List, cx: &App) -> ListRow {
    let row = list_row(
        ("mission.task", task.id as usize),
        util::first_line(&task.title),
    );
    let row = match task.state {
        State::Later => row.leading(dot(Tone::Dim, "Later")).aside("later"),
        State::Next => row.leading(dot(Tone::Dim, "Next")).aside("next"),
        State::Now => row.leading(div().size(ICON_SMALL).child(spinner(Tone::Runs.color(cx)))),
        State::Done => {
            let mark = div().text_color(Tone::Good.color(cx));
            row.leading(mark.child(Icon::Check.size(ICON_SMALL)))
        }
        State::Waiting => row
            .leading(dot(Tone::Waits, "Waits for you"))
            .aside("waits"),
        State::Stuck => row.leading(dot(Tone::Bad, "Stuck")).aside("stuck"),
    };
    let after = (task.state == State::Next)
        .then(|| waits_for(task, list))
        .flatten();
    match task.why.clone().or(after) {
        Some(why) if task.state != State::Done => row.under(why),
        _ => row,
    }
}

fn waits_for(task: &Task, list: &List) -> Option<String> {
    let of = task.after.iter().filter_map(|id| list.task(*id));
    let first = of.into_iter().find(|t| !t.done())?;
    Some(format!("After {}", util::first_line(&first.title)))
}

/// Shows the conversation `by` of one who does a task.
fn open_worker(by: &str, cx: &mut App) {
    let w = Workspace::get(cx);
    let (scope, session) = (w.scope().id().clone(), w.session_id().to_owned());
    let all = chat::chats_of(&scope, &session, cx);
    if let Some(chat) = all.into_iter().find(|chat| chat.key(cx) == by) {
        chat.open(cx);
    }
}
