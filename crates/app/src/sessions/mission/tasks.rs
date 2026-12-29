//! The mission's tasks: what is done now, what comes next, and a line to add one.

use detached_core::sessions::tasks::{Edit, List, State, Stuck, Task};
use detached_core::settings::WorkLimit;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Global,
    IntoElement, ParentElement, Pixels, ScrollHandle, Styled, Subscription, WeakEntity, Window,
    div, px,
};
use kernel::calls::{Scope, ScopeId};
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workset::tasks::{self, Tasks as All};
use kernel::workspace::Workspace;
use kernel::{activity, ui_state};
use kit::Tone;
use kit::basis::{Icon, brings, on_escape, row, small, spinner_in};
use kit::controls::{
    Button, FieldEvent, FieldState, Menu, State as MarkState, button, dot, field, go_on,
    icon_button, item, mark, menu,
};
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::{ICON_SMALL, space};

use super::facts::set;
use super::{Mission, focus_seen};
use crate::{chat, settings, util, waiting};

/// What the field is for.
#[derive(Clone, Copy, PartialEq)]
enum Writes {
    Add,
    /// Words for the task's worker, or an answer to what it waits for.
    Tell(u32),
}

/// What is being written; it stays under its key until its machine has it.
struct Writing {
    what: Writes,
    key: String,
    field: Entity<FieldState>,
    saving: bool,
    _events: Subscription,
}

impl Writing {
    fn words(&self, cx: &App) -> String {
        self.field.read(cx).value().trim().to_owned()
    }

    fn keep(&self, cx: &mut App) {
        match self.words(cx) {
            words if words.is_empty() => ui_state::remove(&self.key, cx),
            words => ui_state::set(&self.key, words, cx),
        }
    }
}

/// The task of a mission whose answer is written as soon as that mission shows.
struct Answers(ScopeId, String, u32);

impl Global for Answers {}

pub(crate) fn answer(scope: ScopeId, mission: String, task: u32, cx: &mut App) {
    cx.set_global(Answers(scope, mission, task));
}

pub(super) struct Tasks {
    of: ScopeId,
    mission: String,
    all: Interest<All>,
    _settings: Option<Subscription>,
    field: Option<Writing>,
    /// What had the keyboard before the field.
    before: Option<FocusHandle>,
    /// The field has just opened and is to be brought into view.
    opened: bool,
    /// Whether every task shows past the summary limit.
    expanded: bool,
}

fn watch(cx: &mut Context<Mission>) -> Interest<All> {
    let scope = Workspace::get(cx).scope().clone();
    Interest::view(tasks::get(cx, scope), cx)
}

fn edit(scope: Scope, session: String, edit: Edit, cx: &mut App) {
    super::acts::report(tasks::edit(cx, scope, session, edit), cx);
}

impl Tasks {
    pub fn new(cx: &mut Context<Mission>) -> Self {
        let w = Workspace::get(cx);
        let (of, mission) = (w.scope().id().clone(), w.session_id().to_owned());
        let settings = Settings::entity_in(cx, &of).map(|s| cx.observe(&s, |_, _, cx| cx.notify()));
        Self {
            of,
            mission,
            all: watch(cx),
            _settings: settings,
            field: None,
            before: None,
            opened: false,
            expanded: false,
        }
    }

    pub fn follow(&mut self, cx: &mut Context<Mission>) {
        let w = Workspace::get(cx);
        let (of, mission) = (w.scope().id().clone(), w.session_id().to_owned());
        if self.of != of {
            *self = Self::new(cx);
        } else {
            if self._settings.is_none() {
                self._settings =
                    Settings::entity_in(cx, &of).map(|s| cx.observe(&s, |_, _, cx| cx.notify()));
            }
            if self.mission != mission {
                self.mission = mission;
                self.expanded = false;
                self.field = None;
            }
        }
    }

    fn list<'a>(&self, cx: &'a App) -> Option<&'a List> {
        let all = self.all.loaded(cx)?.value.as_ref()?;
        all.get(&set(cx)?.id)
    }

    pub fn any(&self, cx: &App) -> bool {
        self.list(cx).is_some_and(|list| !list.tasks.is_empty())
    }

    fn write(&mut self, what: Writes, window: &mut Window, cx: &mut Context<Mission>) {
        self.before = window.focused(cx);
        let hint = match what {
            Writes::Add => "What else is there to do?",
            Writes::Tell(_) => "What should its agent know?",
        };
        let task = match what {
            Writes::Add => "add".to_owned(),
            Writes::Tell(id) => id.to_string(),
        };
        let key = self.of.ui_key("mission.words", &[&self.mission, &task]);
        let words: String = ui_state::get(&key, cx).unwrap_or_default();
        let field = cx.new(|cx| {
            let field = FieldState::new(window, cx).placeholder(hint);
            field.default_value(words)
        });
        go_on(&field, window, cx);
        let _events = cx.subscribe_in(
            &field,
            window,
            |this: &mut Mission, _, e, window, cx| match e {
                FieldEvent::Change => {
                    if let Some(writing) = &this.tasks.field {
                        writing.keep(cx);
                    }
                }
                FieldEvent::PressEnter { .. } => this.tasks.save(window, cx),
                FieldEvent::Blur => this.tasks.leave(cx),
                _ => {}
            },
        );
        self.field = Some(Writing {
            what,
            key,
            field,
            saving: false,
            _events,
        });
        self.opened = true;
        cx.notify();
    }

    /// The task to answer that was asked for from elsewhere.
    pub fn asked(&self, cx: &mut App) -> Option<u32> {
        let Answers(of, mission, task) = cx.try_global()?;
        let task = (*of == self.of && *mission == self.mission).then_some(*task)?;
        cx.remove_global::<Answers>();
        Some(task)
    }

    /// Words begun for the same target stay.
    fn open(&mut self, what: Writes, window: &mut Window, cx: &mut Context<Mission>) {
        match &self.field {
            Some(writing) if writing.what == what => {
                writing
                    .field
                    .update(cx, |field, cx| field.focus(window, cx));
                self.opened = true;
                cx.notify();
            }
            _ => self.write(what, window, cx),
        }
    }

    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Mission>) {
        self.open(Writes::Add, window, cx);
    }

    pub fn tell(&mut self, id: u32, window: &mut Window, cx: &mut Context<Mission>) {
        self.open(Writes::Tell(id), window, cx);
    }

    /// Saves what is written; after a new task the field stays for one more.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Mission>) {
        let Some(writing) = self.field.as_mut().filter(|writing| !writing.saving) else {
            return;
        };
        cx.notify();
        let words = writing.words(cx);
        if words.is_empty() {
            self.field = None;
            focus_seen(window, cx);
            return;
        }
        writing.saving = true;
        let (what, key) = (writing.what, writing.key.clone());
        let w = Workspace::get(cx);
        let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
        let done = match what {
            Writes::Add => tasks::edit(cx, scope, session, Edit::add(words, State::Next)),
            Writes::Tell(id) => tasks::edit(cx, scope, session, Edit::tell(id, words)),
        };
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            _ = this.update_in(cx, |this, window, cx| {
                cx.notify();
                if done.is_ok() {
                    ui_state::remove(&key, cx);
                }
                let writing = this.tasks.field.as_mut().filter(|w| w.key == key);
                if let Some(writing) = writing {
                    writing.saving = false;
                    match (&done, what) {
                        (Err(_), _) => {}
                        (_, Writes::Add) => writing
                            .field
                            .update(cx, |field, cx| field.set_value("", window, cx)),
                        (_, Writes::Tell(_)) => {
                            let here = writing.field.focus_handle(cx).is_focused(window);
                            this.tasks.field = None;
                            if here {
                                focus_seen(window, cx);
                            }
                        }
                    }
                }
                if let Err(e) = done {
                    activity::say(e.to_string(), true, cx);
                }
            });
        })
        .detach();
    }

    fn leave(&mut self, cx: &mut Context<Mission>) {
        if (self.field.as_ref()).is_some_and(|writing| writing.words(cx).is_empty()) {
            self.field = None;
            cx.notify();
        }
    }

    /// Gives the keyboard back; what is written stays in the field.
    fn give_back(&self, window: &mut Window, cx: &mut App) {
        match &self.before {
            Some(focus) => focus.focus(window, cx),
            None => window.blur(cx),
        }
    }

    /// Whether there is more to show than the head and its plus.
    pub fn shows(&self, cx: &App) -> bool {
        self.field.is_some()
            || (self.list(cx)).is_some_and(|l| !l.tasks.is_empty() || !l.decided.is_empty())
    }

    fn line(&mut self, scroll: &ScrollHandle, cx: &Context<Mission>) -> Option<AnyElement> {
        let opened = std::mem::take(&mut self.opened);
        let writing = self.field.as_ref()?;
        let words = field("mission.tasks.field", &writing.field, "A task").disabled(writing.saving);
        let focus = writing.field.focus_handle(cx);
        let mission = cx.weak_entity();
        let line = div()
            .relative()
            .px(space::SM)
            .py(space::XS)
            .child(words)
            .children(opened.then(|| brings(scroll.clone(), whole)));
        let line = on_escape(line, move |window, cx| {
            if !focus.is_focused(window) {
                return false;
            }
            let given = mission.update(cx, |this, cx| this.tasks.give_back(window, cx));
            given.is_ok()
        });
        Some(line.into_any_element())
    }

    /// The task that waits and is being answered, with the field; it stands in `Waits for you`.
    pub fn answered(
        &mut self,
        scroll: &ScrollHandle,
        cx: &Context<Mission>,
    ) -> Option<(u32, AnyElement)> {
        let id = self.answers(cx)?;
        Some((id, self.line(scroll, cx)?))
    }

    fn answers(&self, cx: &App) -> Option<u32> {
        let Writes::Tell(id) = self.field.as_ref()?.what else {
            return None;
        };
        let task = self.list(cx)?.tasks.iter().find(|t| t.id == id)?;
        (task.state == State::Waiting).then_some(id)
    }

    /// None in the plain checkouts.
    pub fn group(&mut self, scroll: &ScrollHandle, cx: &Context<Mission>) -> Option<Section> {
        set(cx)?;
        let field = match self.answers(cx) {
            Some(_) => None,
            None => self.line(scroll, cx),
        };
        let none = List::default();
        let list = self.list(cx).unwrap_or(&none);
        let mut open: Vec<_> = list.tasks.iter().filter(|t| !t.done()).collect();
        open.sort_by_key(|t| {
            if waiting_entry(t, cx).is_some() {
                0
            } else {
                rank(t.state)
            }
        });
        let done: Vec<_> = list.tasks.iter().filter(|t| t.done()).collect();
        let (done_count, total) = (done.len(), list.tasks.len());
        let all_done = total > 0 && done_count == total && self.field.is_none();
        let picked: Vec<&Task> = if self.expanded {
            open.into_iter().chain(done.into_iter().rev()).collect()
        } else if !open.is_empty() {
            // `Waits for you` above names these.
            let rest = open.into_iter().filter(|t| t.state != State::Waiting);
            rest.take(super::LIMIT).collect()
        } else {
            done.into_iter().rev().take(super::LIMIT).collect()
        };
        let has_more = !self.expanded && picked.len() < total;
        let tell_at = self.field.as_ref().and_then(|writing| match writing.what {
            Writes::Add => None,
            Writes::Tell(id) => picked.iter().position(|t| t.id == id),
        });
        let (above_field, below_field) = match (tell_at, field) {
            (Some(at), Some(field)) => (None, Some((at, field))),
            (_, field) => (field, None),
        };
        let mut rows: Vec<_> = picked
            .into_iter()
            .enumerate()
            .map(|(at, task)| self.row(at, task, list, cx))
            .collect();
        if has_more {
            rows.push(
                list_row("mission.tasks.all", "All tasks")
                    .leading(div().size(ICON_SMALL))
                    .tone(Tone::Dim)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tasks.expanded = true;
                        cx.notify();
                    })),
            );
        }
        let plus = icon_button("mission.tasks.add", Icon::Plus, "Add a task")
            .on_click(cx.listener(|this, _, window, cx| this.tasks.add(window, cx)));
        let paused = list.paused;
        let w = Workspace::get(cx);
        let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
        let hold = button(
            "mission.tasks.pause",
            if paused { "Go on" } else { "Pause" },
        )
        .quiet()
        .on_click(move |_, _, cx| edit(scope.clone(), session.clone(), Edit::pause(!paused), cx));
        let runs = list
            .tasks
            .iter()
            .any(|t| matches!(t.state, State::Now | State::Next));
        let action = row()
            .gap(space::XS)
            .children((paused || runs).then_some(hold))
            .child(plus);
        let decided = (!list.decided.is_empty()).then(|| {
            let rows = list.decided.iter().rev().take(5).enumerate();
            section("mission.decided", "Decided")
                .rows(rows.map(|(i, d)| {
                    list_row(("mission.decided", i), d.text.clone())
                        .aside(util::ago(d.at, util::now()))
                }))
                .into_any_element()
        });
        let stopped = (!list.stopped.is_empty() && list.paused).then(|| {
            div()
                .px(space::SM)
                .child(small(list.stopped.clone()).dim().wraps())
                .into_any_element()
        });
        let s = section("mission.tasks", "Tasks").action(action);
        if !self.shows(cx) {
            return Some(s);
        }
        let s = s
            .folded(self.field.is_none() && super::folded("tasks", all_done, cx))
            .on_fold(|to, _, cx| super::set_folded("tasks", to, cx))
            .above(stopped.into_iter().chain(above_field))
            .rows(rows)
            .children(decided);
        let s = match below_field {
            Some((at, field)) => s.below(at, field),
            None => s,
        };
        Some(match total > 0 {
            true => s.summary(format!("{done_count} of {total}")),
            false => s,
        })
    }

    fn row(&self, at: usize, task: &Task, list: &List, cx: &Context<Mission>) -> ListRow {
        let id = task.id;
        let wait = waiting_entry(task, cx);
        let row = line(task, list, wait.as_ref(), cx);
        let row = match (wait, &task.by) {
            (Some(entry), _) => row.on_click(move |_, _, cx| waiting::open(&entry, cx)),
            (None, Some(by)) => {
                let by = by.clone();
                row.on_click(move |_, _, cx| open_worker(&by, cx))
            }
            (None, None) => row,
        };
        let forbidden = workers_forbidden(cx);
        let offer = match task.state {
            State::Next | State::Stuck if forbidden => Some(
                button(("mission.task.limits", id as usize), "Limits and prices")
                    .on_click(|_, _, cx| settings::open(cx, "usage")),
            ),
            State::Stuck => allow(task, cx),
            _ => None,
        };
        let row = match offer {
            Some(button) => row.offers(button),
            None => row,
        };
        let w = Workspace::get(cx);
        let target = (w.scope().clone(), w.session_id().to_owned());
        let row = match task.state {
            State::Later | State::Next => {
                let (scope, session) = target.clone();
                row.action(
                    icon_button("start", Icon::Next, "Start now")
                        .grey(forbidden.then(|| Stuck::Forbidden.to_person()))
                        .on_click(move |_, _, cx| {
                            edit(scope.clone(), session.clone(), Edit::start_now(id), cx);
                        }),
                )
            }
            State::Waiting | State::Stuck => row.action(
                icon_button("answer", Icon::Chat, "Answer").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.tasks.tell(id, window, cx);
                    },
                )),
            ),
            State::Now | State::Done => row,
        };
        let (state, near) = (task.state, neighbours(list, task));
        let can_defer = state == State::Stuck || state == State::Now && !has_live_worker(task, cx);
        let mission = cx.weak_entity();
        let for_menu = mission.clone();
        let row = row.right_click(move |_| {
            acts(
                target.clone(),
                id,
                state,
                (can_defer, forbidden),
                near,
                &for_menu,
            )
        });
        if !waits(state) {
            return row;
        }
        let place = ("mission.task.place", id as usize);
        let what = (Moved(id), task_title(&task.title).into());
        row.movable(place, at, what, move |Moved(from), _, cx| {
            put(&mission, *from, |_| Some(id), cx);
        })
    }
}

/// How far to scroll until all of `place` is in the view.
fn whole(place: Bounds<Pixels>, view: Bounds<Pixels>) -> Pixels {
    match place.top() < view.top() {
        true => place.top() - view.top(),
        false => (place.bottom() - view.bottom()).max(px(0.)),
    }
}

/// A task that is dragged.
#[derive(Clone)]
struct Moved(u32);

/// Whether a task in `state` can be put in another place.
fn waits(state: State) -> bool {
    matches!(state, State::Next | State::Later)
}

/// Puts task `id` where `on` stands, in its state: after it when it comes from above.
fn to_place_of(list: &List, id: u32, on: u32) -> Option<Edit> {
    let place = |id| {
        let at = list.tasks.iter().position(|t| t.id == id)?;
        Some((rank(list.tasks[at].state), at))
    };
    let (from, to) = (place(id)?, place(on)?);
    let state = list.task(on)?.state;
    let after = |t: &&Task| t.state == state && t.id != id;
    let before = match from < to {
        true => list.tasks[to.1 + 1..].iter().find(after).map(|t| t.id),
        false => Some(on),
    };
    let mut edit = Edit::place(id, before);
    edit.items[0].state = (list.task(id)?.state != state).then_some(state);
    Some(edit)
}

/// Puts the task `id` in the place of another in the list as it is now.
fn put(
    mission: &WeakEntity<Mission>,
    id: u32,
    on: impl FnOnce(&List) -> Option<u32>,
    cx: &mut App,
) {
    let mission = mission.upgrade();
    let list = mission.as_ref().and_then(|m| m.read(cx).tasks.list(cx));
    if let Some(moved) = list.and_then(|list| to_place_of(list, id, on(list)?)) {
        let w = Workspace::get(cx);
        let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
        edit(scope, session, moved, cx);
    }
}

/// The tasks of the same state right before this one and after it.
fn neighbours(list: &List, task: &Task) -> [Option<u32>; 2] {
    let same = list.tasks.iter().filter(|t| t.state == task.state);
    let same: Vec<_> = same.map(|t| t.id).collect();
    let at = same.iter().position(|id| *id == task.id).unwrap_or(0);
    let up = at.checked_sub(1).and_then(|up| same.get(up));
    [up, same.get(at + 1)].map(|id| id.copied())
}

fn acts(
    target: (Scope, String),
    id: u32,
    state: State,
    (can_defer, forbidden): (bool, bool),
    near: [Option<u32>; 2],
    of: &WeakEntity<Mission>,
) -> Menu {
    let to = {
        let (scope, session) = target.clone();
        move |id_: &'static str, words: &'static str, to: State| {
            let (scope, session) = (scope.clone(), session.clone());
            item(id_, words).on_click(move |_, cx| {
                edit(scope.clone(), session.clone(), Edit::set_state(id, to), cx);
            })
        }
    };
    let all = menu();
    let all = match state {
        State::Later => all.item(to("next", "Do it next", State::Next)),
        State::Next => all.item(to("later", "Leave it for later", State::Later)),
        State::Stuck => {
            let (scope, session) = target.clone();
            all.item(
                item("retry", "Try again")
                    .off(forbidden.then(|| Stuck::Forbidden.to_person()))
                    .on_click(move |_, cx| {
                        edit(scope.clone(), session.clone(), Edit::start_now(id), cx);
                    }),
            )
            .item(to("later", "Leave it for later", State::Later))
        }
        State::Now if can_defer => all.item(to("later", "Leave it for later", State::Later)),
        State::Done => all.item(to("again", "Not done yet", State::Later)),
        State::Now | State::Waiting => all,
    };
    let all = match state {
        State::Done => all,
        _ => all.item(to("done", "It is done", State::Done)),
    };
    let ways = [("up", "Move up", 0), ("down", "Move down", 1)].into_iter();
    let ways = ways.zip(near).filter(|_| waits(state));
    let all = ways.fold(all, |all, ((way, words, side), to)| match to {
        Some(_) => {
            let of = of.clone();
            all.item(item(way, words).on_click(move |_, cx| {
                put(&of, id, |list| neighbours(list, list.task(id)?)[side], cx);
            }))
        }
        None => all,
    });
    let (scope, session) = target;
    let drop = item("drop", "Remove").danger();
    all.line().item(drop.on_click(move |_, cx| {
        edit(scope.clone(), session.clone(), Edit::drop_task(id), cx);
    }))
}

fn rank(state: State) -> u8 {
    match state {
        State::Now => 0,
        State::Waiting => 1,
        State::Stuck => 2,
        State::Next => 3,
        State::Later => 4,
        State::Done => 5,
    }
}

fn has_live_worker(task: &Task, cx: &App) -> bool {
    let by = task
        .by
        .as_deref()
        .or_else(|| task.run.as_ref()?.worker.as_deref());
    let Some(by) = by else {
        return false;
    };
    let scope = Workspace::get(cx).scope().id();
    kernel::inbox::workers(scope, cx).any(|s| {
        let s = s.read(cx);
        s.busy() && (s.id.as_deref() == Some(by) || s.entry_id() == by)
    })
}

fn waiting_entry(task: &Task, cx: &App) -> Option<Entry> {
    if task.done() {
        return None;
    }
    let by = task
        .by
        .as_deref()
        .or_else(|| task.run.as_ref()?.worker.as_deref())?;
    let scope = Workspace::get(cx).scope().id();
    Waiting::get(cx)
        .entries()
        .find(|entry| {
            let Kind::Ask { session, .. } = &entry.kind else {
                return false;
            };
            let Some(run) = session.upgrade() else {
                return false;
            };
            let run = run.read(cx);
            run.workspace() == scope && (run.id.as_deref() == Some(by) || run.entry_id() == by)
        })
        .cloned()
}

pub(super) fn task_title(title: &str) -> String {
    title.lines().next().unwrap_or_default().trim().to_owned()
}

fn line(task: &Task, list: &List, wait: Option<&Entry>, cx: &App) -> ListRow {
    let title = task_title(&task.title);
    let row = list_row(("mission.task", task.id as usize), title.clone()).tip(title);
    let row = row.beside_text();
    let row = if wait.is_some() {
        row.leading(mark(MarkState::Waiting)).aside("Waits for you")
    } else {
        match task.state {
            State::Later => row.leading(dot(Tone::Dim, "Later")).aside("later"),
            State::Next => row.leading(dot(Tone::Dim, "Next")).aside("next"),
            State::Now => row.leading(spinner_in(ICON_SMALL, Tone::Runs.color(cx))),
            State::Done => {
                let mark = div().text_color(Tone::Good.color(cx));
                row.leading(mark.child(Icon::Check.size(ICON_SMALL)))
            }
            State::Waiting => row
                .leading(dot(Tone::Waits, "Waits for you"))
                .aside("waits"),
            State::Stuck => row.leading(dot(Tone::Bad, "Stuck")).aside("stuck"),
        }
    };
    let asked = wait.and_then(|entry| chat::entry_summary(entry, cx));
    let after = (task.state == State::Next)
        .then(|| waits_for(task, list))
        .flatten();
    match asked
        .or_else(|| task.why.as_deref().map(|why| show_why(why, list)))
        .or(after)
    {
        Some(why) if task.state != State::Done => row.under(why),
        _ => row,
    }
}

fn workers_forbidden(cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    Settings::in_scope(cx, scope).is_some_and(|s| WorkLimit::read(s) == WorkLimit::None)
}

/// The button that lets agents work where the task is, and starts it.
fn allow(task: &Task, cx: &App) -> Option<Button> {
    let id = task.id;
    let w = Workspace::get(cx);
    let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
    let start = move |cx: &mut App| edit(scope.clone(), session.clone(), Edit::start_now(id), cx);
    let mut repos = w.session_repos().iter();
    let repo = task
        .repo
        .clone()
        .or_else(|| repos.next().map(|r| r.path.clone()))?;
    settings::let_agents_work(("mission.task.allow", id as usize), &repo, start, cx)
}

/// Turns numeric task ids written by `claim` ("After 1, 2" or "After 1: …") into titles.
fn show_why(why: &str, list: &List) -> String {
    let Some(rest) = why.strip_prefix("After ") else {
        return why.to_owned();
    };
    let (ids, tail) = rest.find(':').map_or((rest, ""), |i| rest.split_at(i));
    let title = |id: &str| Some(task_title(&list.task(id.parse().ok()?)?.title));
    match ids.split(", ").map(title).collect::<Option<Vec<_>>>() {
        Some(titles) => format!("After {}{tail}", titles.join(", ")),
        None => why.to_owned(),
    }
}

fn waits_for(task: &Task, list: &List) -> Option<String> {
    let of = task.after.iter().filter_map(|id| list.task(*id));
    let first = of.into_iter().find(|t| !t.done())?;
    Some(format!("After {}", task_title(&first.title)))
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

#[cfg(test)]
mod tests {
    use gpui_kit::{point, size};

    use super::*;

    fn list(states: &[State]) -> List {
        let task = |(i, state): (usize, &State)| Task {
            id: i as u32 + 1,
            state: *state,
            ..Task::default()
        };
        let mut list = List::default();
        list.tasks = states.iter().enumerate().map(task).collect();
        list
    }

    #[test]
    fn a_task_comes_after_the_row_from_above_and_before_it_from_below() {
        use State::{Later, Next};
        let list = list(&[Later, Next, Later, Later, Next]);
        let to = |id, on| {
            let edit = to_place_of(&list, id, on).unwrap();
            (edit.items[0].before, edit.items[0].state)
        };
        assert_eq!(to(1, 3), (Some(4), None));
        assert_eq!(to(1, 4), (Some(0), None));
        assert_eq!(to(4, 1), (Some(1), None));
        assert_eq!(to(4, 2), (Some(2), Some(Next)));
        assert_eq!(to(2, 1), (Some(3), Some(Later)));
        assert_eq!(neighbours(&list, &list.tasks[2]), [Some(1), Some(4)]);
    }

    #[test]
    fn a_field_out_of_sight_is_scrolled_to_whole() {
        let at =
            |top: f32, height: f32| Bounds::new(point(px(0.), px(top)), size(px(9.), px(height)));
        let by = |top| whole(at(top, 20.), at(100., 200.));
        assert_eq!(
            [by(80.), by(100.), by(280.), by(290.)].map(f32::from),
            [-20., 0., 0., 10.]
        );
    }
}
