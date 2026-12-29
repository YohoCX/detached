//! The missions in the menu and, after them, the chats without one: one steady list with state filters.

use std::collections::HashSet;
use std::rc::Rc;

use detached_core::sessions::{MAIN, Stage, Workset};
use gpui_kit::base::{Button as BaseButton, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Context, Entity, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Subscription, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{EditSession, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{On, column, ring_inside, row, target, tiny};
use kit::controls::{FieldEvent, FieldState, Menu, State, button, field, item, mark, menu, tip};
use kit::patterns::{Carried, empty, list_row, movable};
use kit::tokens::{height, space, width};
use serde::{Deserialize, Serialize};

use super::{Shell, data};
use crate::chat::SessionChat;
use crate::{chat, dock, pages, sessions, settings, util};

const ORDER_PREFIX: &str = "missions.order";
const FILTER_PREFIX: &str = "missions.filter";
const FILTERS: [Filter; 3] = [Filter::Waiting, Filter::Running, Filter::Ready];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Filter {
    Waiting,
    Running,
    Ready,
}

impl Filter {
    fn state(self) -> State {
        match self {
            Self::Waiting => State::Waiting,
            Self::Running => State::Running,
            Self::Ready => State::Ready,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Waiting => "missions.filter.waiting",
            Self::Running => "missions.filter.running",
            Self::Ready => "missions.filter.ready",
        }
    }

    fn empty_words(self) -> &'static str {
        match self {
            Self::Waiting => "Nothing waits for you",
            Self::Running => "Nothing works",
            Self::Ready => "Nothing is ready",
        }
    }
}

#[derive(Clone)]
struct Moved {
    id: String,
    place: u8,
}

enum Of {
    Mission(Workset),
    /// A chat begun without a mission.
    Chat(SessionChat),
}

impl Of {
    fn id(&self) -> String {
        match self {
            Self::Mission(set) => set.id.clone(),
            Self::Chat(chat) => chat_id(&chat.tab.repo, chat.tab.n),
        }
    }

    fn name(&self, cx: &App) -> String {
        match self {
            Self::Mission(set) => set.name.clone(),
            Self::Chat(chat) => chat.title(cx),
        }
    }

    fn touched(&self, cx: &App) -> Option<i64> {
        match self {
            Self::Mission(set) => data::touched(&set.id, cx),
            Self::Chat(chat) => data::chat_touched(chat.tab.chat.as_ref()?.read(cx), cx),
        }
    }

    fn open(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Mission(set) => sessions::resume(&set.id, window, cx),
            Self::Chat(chat) => {
                super::enter_session(window, cx);
                chat.open(cx);
            }
        }
    }
}

fn chat_id(repo: &str, n: u32) -> String {
    format!("{repo}#{n}")
}

/// The row of what is open: a mission or a chat without one.
fn current(cx: &App) -> String {
    let w = Workspace::get(cx);
    let chat = |doc: &Doc| match doc {
        Doc::Chat { repo, n } if w.session_id() == MAIN => Some(chat_id(repo, *n)),
        _ => None,
    };
    // One that was just opened is not in the dock yet.
    let row = w.shown().and_then(chat);
    row.or_else(|| chat(&dock::chat(cx)?.read(cx).doc))
        .unwrap_or_else(|| w.session_id().to_owned())
}

/// What waits for the person first, then what is ready, what works and what sleeps.
fn place(state: State) -> u8 {
    match state {
        State::Waiting => 0,
        State::Ready => 1,
        State::Running => 2,
        State::Quiet => 3,
    }
}

struct Entry {
    of: Of,
    id: String,
    state: State,
    place: u8,
    meta: data::SessionRowMeta,
}

struct Plan {
    counts: [usize; 3],
    filter: Option<Filter>,
    rows: Vec<Entry>,
    picked: Option<String>,
    has_any: bool,
}

/// Where a mission's name is edited.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    Menu,
    Head,
}

pub(super) struct Renaming {
    pub id: String,
    pub spot: Spot,
    name: Entity<FieldState>,
    was: String,
    scope: Scope,
    saving: bool,
    _sub: Subscription,
}

impl Shell {
    pub(super) fn rename(
        &mut self,
        id: &str,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sessions = Workspace::get(cx).sessions();
        let Some(was) = sessions.iter().find(|s| s.id == id).map(|s| s.name.clone()) else {
            return;
        };
        let name = cx.new(|cx| FieldState::new(window, cx));
        name.update(cx, |field, cx| {
            field.set_value(was.clone(), window, cx);
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        let _sub = cx.subscribe_in(&name, window, |this, _, e: &FieldEvent, window, cx| {
            match e {
                FieldEvent::PressEnter { .. } => this.save_name(window, cx),
                FieldEvent::Blur => this.save_name(window, cx),
                _ => return,
            }
            cx.notify();
        });
        self.renaming = Some(Renaming {
            id: id.into(),
            spot,
            name,
            was,
            scope: Workspace::get(cx).scope().clone(),
            saving: false,
            _sub,
        });
        cx.notify();
    }

    fn close_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_keys = |edit: Renaming| edit.name.focus_handle(cx).is_focused(window);
        if self.renaming.take().is_some_and(has_keys) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Closes the field once the mission has its name; an empty one leaves the name as it was.
    pub(super) fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.renaming.as_mut().filter(|edit| !edit.saving) else {
            return;
        };
        let name = edit.name.read(cx).value().trim().to_string();
        if name.is_empty() || name == edit.was {
            return self.close_name(window, cx);
        }
        edit.saving = true;
        let id = edit.id.clone();
        let rename = EditSession::Rename {
            id: id.clone(),
            name,
        };
        let work = edit.scope.edit_session(cx, rename);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = work.await;
            _ = this.update_in(cx, |this, window, cx| {
                if let Some(edit) = this.renaming.as_mut().filter(|edit| edit.id == id) {
                    edit.saving = false;
                    if done.is_ok() {
                        this.close_name(window, cx);
                    }
                }
                if let Err(e) = done {
                    kernel::activity::say(e.to_string(), true, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn name_field(
        &self,
        id: &str,
        spot: Spot,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let edit = self.renaming.as_ref()?;
        (edit.id == id && edit.spot == spot).then(|| {
            div()
                .w_full()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_name(window, cx);
                    }
                }))
                .child(
                    field("mission.name", &edit.name, "Name of the mission").disabled(edit.saving),
                )
        })
    }
}

pub(super) fn rename_current(window: &mut Window, cx: &mut App) {
    super::enter_session(window, cx);
    let id = Workspace::get(cx).session_id().to_string();
    if let Some(shell) = super::shell(window, cx) {
        shell.update(cx, |shell, cx| shell.rename(&id, Spot::Head, window, cx));
    }
}

fn state(signal: Tone) -> State {
    match signal {
        Tone::Waits | Tone::Bad => State::Waiting,
        Tone::Runs => State::Running,
        Tone::Good => State::Ready,
        _ => State::Quiet,
    }
}

pub(super) fn mark_of(id: &str, cx: &App) -> State {
    let sets = Workspace::get(cx).sessions();
    state(data::session_signal(cx, sets.iter().find(|set| set.id == id)).signal)
}

fn order_key(scope: &ScopeId) -> String {
    scope.ui_key(ORDER_PREFIX, &[])
}

fn filter_key(scope: &ScopeId) -> String {
    scope.ui_key(FILTER_PREFIX, &[])
}

fn set_filter(filter: Option<Filter>, cx: &mut App) {
    let scope = Workspace::get(cx).scope().id().clone();
    ui_state::set(&filter_key(&scope), filter, cx);
}

fn toggle_filter(filter: Filter, cx: &mut App) {
    let key = filter_key(Workspace::get(cx).scope().id());
    let current: Option<Filter> = ui_state::get(&key, cx);
    let next = (current != Some(filter)).then_some(filter);
    set_filter(next, cx);
}

/// Unknown ids go first in newest-first order, then the saved order.
fn ordered_ids(newest_first: &[&str], saved: &[String]) -> Vec<usize> {
    let mut seen = HashSet::with_capacity(newest_first.len());
    let mut out = Vec::with_capacity(newest_first.len());
    for (ix, id) in newest_first.iter().enumerate() {
        if !saved.iter().any(|s| s == id) && seen.insert(*id) {
            out.push(ix);
        }
    }
    for id in saved {
        if let Some(ix) = newest_first.iter().position(|n| n == id)
            && seen.insert(newest_first[ix])
        {
            out.push(ix);
        }
    }
    out
}

/// Moves `from` to `onto`'s slot: after it from above, before it from below.
fn reorder(ids: &mut Vec<String>, from: &str, onto: &str) -> bool {
    let Some(a) = ids.iter().position(|id| id == from) else {
        return false;
    };
    let Some(b) = ids.iter().position(|id| id == onto) else {
        return false;
    };
    if a == b {
        return false;
    }
    let item = ids.remove(a);
    ids.insert(b, item);
    true
}

fn move_mission(from: &str, onto: &str, cx: &mut App) {
    let (scope, mut ids) = {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let saved: Vec<String> = ui_state::get(&order_key(&scope), cx).unwrap_or_default();
        let newest: Vec<&str> = w
            .sessions()
            .iter()
            .filter(|s| s.visible())
            .rev()
            .map(|s| s.id.as_str())
            .collect();
        let ids: Vec<String> = ordered_ids(&newest, &saved)
            .into_iter()
            .map(|ix| newest[ix].to_owned())
            .collect();
        (scope, ids)
    };
    if reorder(&mut ids, from, onto) {
        ui_state::set(&order_key(&scope), ids, cx);
    }
}

/// `whole` leaves the filter out.
fn plan(shell: &mut Shell, whole: bool, window: &Window, cx: &App) -> Plan {
    let (scope, newest) = {
        let w = Workspace::get(cx);
        let scope = w.scope().id().clone();
        let visible = w.sessions().iter().filter(|s| s.visible());
        let newest: Vec<Workset> = visible.rev().cloned().collect();
        (scope, newest)
    };
    let picked = pages::is_open(pages::MISSION, window, cx).then(|| current(cx));
    let saved: Vec<String> = ui_state::get(&order_key(&scope), cx).unwrap_or_default();
    let filter = ui_state::get(&filter_key(&scope), cx).filter(|_: &Filter| !whole);
    let newest_ids: Vec<&str> = newest.iter().map(|s| s.id.as_str()).collect();
    let order = ordered_ids(&newest_ids, &saved);
    let mut counts = [0; 3];
    let mut all = Vec::with_capacity(order.len());
    let missions = order.into_iter().map(|ix| Of::Mission(newest[ix].clone()));
    let chats = chat::chats_of(&scope, MAIN, cx).into_iter();
    let chats = chats.filter(SessionChat::can_end).map(Of::Chat);
    for of in missions.chain(chats) {
        let meta = match &of {
            Of::Mission(set) => data::session_signal(cx, Some(set)),
            Of::Chat(chat) => data::chat_signal(chat, cx),
        };
        let at = state(meta.signal);
        match at {
            State::Waiting => counts[0] += 1,
            State::Running => counts[1] += 1,
            State::Ready => counts[2] += 1,
            State::Quiet => {}
        }
        all.push(Entry {
            id: of.id(),
            of,
            state: at,
            place: place(at),
            meta,
        });
    }
    // The mission at hand goes up when it wants the person, and down only once it is left.
    let at_hand = all.iter().find(|row| Some(&row.id) == picked.as_ref());
    shell.held = at_hand.map(|row| {
        let was = shell.held.take().filter(|(id, _)| *id == row.id);
        let at = row.place;
        (row.id.clone(), was.map_or(at, |(_, was)| was.min(at)))
    });
    if let Some((id, at)) = &shell.held
        && let Some(row) = all.iter_mut().find(|row| row.id == *id)
    {
        row.place = *at;
    }
    all.sort_by_key(|row| row.place);
    let has_any = !all.is_empty();
    let fits = |entry: &Entry| filter.is_none_or(|filter| entry.state == filter.state());
    let rows = all.into_iter().filter(fits).collect();
    Plan {
        counts,
        filter,
        rows,
        picked,
        has_any,
    }
}

pub(super) fn step(by: isize, window: &mut Window, cx: &mut App) {
    let Some(shell) = super::shell(window, cx) else {
        return;
    };
    let whole = !super::menu_shown(window, cx);
    let Plan { rows, picked, .. } = shell.update(cx, |shell, cx| plan(shell, whole, window, cx));
    if rows.is_empty() {
        return;
    }
    let next = match rows.iter().position(|row| Some(&row.id) == picked.as_ref()) {
        Some(ix) => (ix as isize + by).rem_euclid(rows.len() as isize) as usize,
        None if by < 0 => rows.len() - 1,
        None => 0,
    };
    rows[next].of.open(window, cx);
}

pub(super) fn list(
    shell: &mut Shell,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let Plan {
        counts,
        filter,
        rows,
        picked,
        has_any,
    } = plan(shell, false, window, cx);
    let show_head = has_any || filter.is_some();
    let empty_view = rows.is_empty().then_some(filter).flatten().map(|active| {
        let show_all = button("missions.show-all", "Show all").on_click(|_, window, cx| {
            set_filter(None, cx);
            window.refresh();
        });
        empty(active.empty_words())
            .id("missions.empty")
            .button(show_all)
    });
    let rows: Vec<AnyElement> = rows
        .into_iter()
        .enumerate()
        .map(|(at, entry)| mission(shell, at, entry, picked.as_deref(), cx))
        .collect();
    column()
        .id("sessions.rows")
        .test_support()
        .role(gpui_kit::Role::List)
        .aria_label("Missions")
        .relative()
        .gap_0()
        .child(kit::basis::anchor("missions"))
        .children(show_head.then(|| head(counts, filter, cx)))
        .children(rows)
        .children(empty_view)
}

fn head(counts: [usize; 3], active: Option<Filter>, cx: &App) -> impl IntoElement + use<> {
    let marks = FILTERS
        .into_iter()
        .zip(counts)
        .map(|(filter, count)| filter_mark(filter, count, active == Some(filter), cx));
    row()
        .id("missions.head")
        .test_support()
        .flex_none()
        .flex_wrap()
        .mb(space::XS)
        .pl(space::SM)
        .pr(space::XS)
        .justify_between()
        .child(tiny("Missions").faint())
        .child(
            row()
                .id("missions.filters")
                .test_support()
                .flex_wrap()
                .gap(space::XS)
                .children(marks),
        )
}

fn filter_mark(filter: Filter, n: usize, pressed: bool, cx: &App) -> impl IntoElement + use<> {
    let c = kit::colors(cx);
    let state = filter.state();
    let word = state.word();
    let disabled = n == 0 && !pressed;
    let label: SharedString = format!("{word} {n}").into();
    let count_view = div()
        .flex()
        .flex_none()
        .justify_center()
        .min_w(width::letters(2))
        .child(tiny(n.to_string()).tone(if pressed { Tone::Ink } else { Tone::Dim }));
    BaseButton::new(filter.id())
        .accessibility_label(label.clone())
        .disabled(disabled)
        .selected(pressed)
        .aria_toggled(pressed.into())
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .relative()
        .flex_none()
        .h(height::tag())
        .px(space::XS)
        .gap(space::XS)
        .rounded_full()
        .text_color(if pressed { c.t1 } else { c.t2 })
        .when(pressed, |b| b.bg(c.sel))
        .when(disabled, |b| b.opacity(0.45))
        .when(!disabled, |b| {
            b.cursor_pointer()
                .hover(move |s| s.bg(if pressed { c.sel } else { c.hov }).text_color(c.t1))
                .on_click(move |_, window, cx| {
                    toggle_filter(filter, cx);
                    window.refresh();
                })
        })
        .focus_visible(move |s| ring_inside(s, c))
        .when(disabled, |b| b.aria_description("No missions"))
        .tooltip(tip(match disabled {
            true => format!("{word}: no missions").into(),
            false => SharedString::from(word),
        }))
        .children((!disabled).then(|| target(None, Some(label))))
        .child(mark(state))
        .child(count_view)
}

fn mission(
    shell: &Shell,
    at: usize,
    entry: Entry,
    picked: Option<&str>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let Entry {
        of,
        id,
        state: at_state,
        place,
        meta,
    } = entry;
    let name = SharedString::from(of.name(cx));
    if let Some(name) = shell.name_field(&id, Spot::Menu, cx) {
        return name.into_any_element();
    }
    let since = of
        .touched(cx)
        .map(|at| util::age((util::now() - at / 1000).max(0)));
    let aside = since.filter(|_| meta.work.is_none());
    let row = list_row(
        SharedString::from(format!("sessions.row.{id}")),
        name.clone(),
    )
    .on(On::Ground)
    .beside_text()
    .leading(mark(at_state))
    .picked(picked == Some(id.as_str()))
    .unread(matches!(at_state, State::Waiting | State::Ready));
    let row = match aside {
        Some(aside) => row.aside(aside),
        None => row,
    };
    let tasks = kernel::workset::tasks::progress(cx, &id);
    let under = tasks
        .filter(|(done, total)| done < total)
        .map(|(done, total)| format!("{done} of {total}"));
    let under = [meta.work.clone(), under, meta.now.clone()]
        .into_iter()
        .flatten();
    let under = under.collect::<Vec<_>>().join(" · ");
    let row = row.under(match under.is_empty() {
        true => meta.repositories.clone(),
        false => under,
    });
    let about = tasks
        .map(|(done, total)| format!("{done} of {total} tasks done"))
        .into_iter()
        .chain(meta.work)
        .chain(meta.now)
        .chain([meta.repositories])
        .collect::<Vec<_>>()
        .join("\n");
    let of = Rc::new(of);
    let open = of.clone();
    let shell = cx.entity().downgrade();
    let is_mission = matches!(*of, Of::Mission(_));
    let row = row
        .tip(format!("{name}\n{about}"))
        .on_click(move |_, window, cx| open.open(window, cx))
        .right_click(move |cx| match &*of {
            Of::Mission(set) => acts(set, Spot::Menu, shell.clone(), cx),
            Of::Chat(chat) => chat.menu(cx),
        });
    if !is_mission {
        return row.into_any_element();
    }
    let target_id = id.clone();
    let row_id = SharedString::from(format!("sessions.place.{id}"));
    movable(
        row_id,
        Axis::Vertical,
        at,
        (Moved { id, place }, name),
        row,
        move |from, window, cx| {
            move_mission(&from.id, &target_id, cx);
            window.refresh();
        },
    )
    .can_drop(move |row, _, _| {
        row.downcast_ref::<Carried<Moved>>()
            .is_some_and(|row| row.what.place == place)
    })
    .into_any_element()
}

/// What is done with a whole mission, for its row and for the `…` of its head.
pub(super) fn acts(set: &Workset, spot: Spot, shell: WeakEntity<Shell>, cx: &App) -> Menu {
    let off =
        (!Workspace::get(cx).scope().is_connected()).then_some("Its machine is not connected");
    let rename = set.id.clone();
    let add = set.clone();
    let finish = set.id.clone();
    let archive = set.clone();
    let delete = set.clone();
    let mut acts = menu()
        .item(
            item("rename", "Rename")
                .grey(off)
                .on_click(move |window, cx| {
                    _ = shell.update(cx, |shell, cx| shell.rename(&rename, spot, window, cx));
                }),
        )
        .item(
            item("add", "Add a repository…")
                .grey(off)
                .on_click(move |window, cx| sessions::provision::add_to(add.clone(), window, cx)),
        );
    if set.members.iter().any(|member| member.claims_path()) {
        let (id, name) = (set.id.clone(), set.name.clone());
        acts = acts.item(
            item("worktrees", "Remove its worktrees from disk…")
                .grey(off)
                .on_click(move |window, cx| {
                    let of = (Workspace::get(cx).scope().clone(), id.clone(), name.clone());
                    settings::remove_worktrees_of(vec![of], vec![], window, cx);
                }),
        );
    }
    if set.members.len() > 1 {
        let without = set.members.iter().fold(menu(), |menu, member| {
            let repo = member.repo.clone();
            let name = Workspace::get(cx).name_of(&repo).to_owned();
            let id = SharedString::from(format!("without-{repo}"));
            let of = set.clone();
            let less = move |window: &mut Window, cx: &mut App| {
                let scope = Workspace::get(cx).scope().clone();
                settings::take_out(scope, &of, repo.clone(), window, cx);
            };
            menu.item(item(id, name).on_click(less))
        });
        acts = acts.item(
            item("without", "Take a repository out of the mission")
                .inside(without)
                .grey(off),
        );
    }
    let broken = |m: &detached_core::sessions::Member| !m.state.usable();
    if set
        .members
        .iter()
        .any(|m| broken(m) || m.stage != Stage::Ready)
    {
        let scope = Workspace::get(cx).scope().clone();
        let gone = set.members.iter().filter(|m| m.state.is_gone());
        let gone: Vec<_> = gone.map(|m| m.repo.clone()).collect();
        if !gone.is_empty() {
            let (scope, id) = (scope.clone(), set.id.clone());
            acts = acts.item(
                item("drop", "Drop the missing repositories")
                    .grey(off)
                    .on_click(move |_, cx| {
                        sessions::provision::drop_members_now(
                            scope.clone(),
                            id.clone(),
                            gone.clone(),
                            cx,
                        );
                    }),
            );
        }
        let set = set.clone();
        acts = acts.item(item("details", "Worktree details…").grey(off).on_click(
            move |window, cx| {
                sessions::provision::recover(scope.clone(), set.clone(), window, cx);
            },
        ));
    }
    acts.line()
        .item(
            item("finish", "Finish…")
                .grey(off)
                .on_click(move |window, cx| {
                    sessions::open_finish(&finish, window, cx);
                }),
        )
        .item(
            item("archive", "Archive")
                .grey(off)
                .on_click(move |window, cx| {
                    sessions::provision::archive_set(archive.clone(), window, cx);
                }),
        )
        .item(
            item("delete", "Delete…")
                .danger()
                .grey(off)
                .on_click(move |_, cx| sessions::ask_delete(&delete, cx)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_ids_puts_new_missions_first_then_saved_order_and_drops_gone() {
        let newest = ["d", "c", "b", "a"];
        let saved: Vec<String> = ["b", "gone", "a", "b", "c"].map(String::from).into();
        let got: Vec<&str> = ordered_ids(&newest, &saved)
            .into_iter()
            .map(|ix| newest[ix])
            .collect();
        assert_eq!(got, ["d", "b", "a", "c"]);
        let fresh: Vec<&str> = ordered_ids(&newest, &[])
            .into_iter()
            .map(|ix| newest[ix])
            .collect();
        assert_eq!(fresh, ["d", "c", "b", "a"]);
    }

    #[test]
    fn reorder_moves_after_from_above_and_before_from_below() {
        let mut ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).into();
        assert!(reorder(&mut ids, "a", "c"));
        assert_eq!(ids, ["b", "c", "a", "d"]);
        assert!(reorder(&mut ids, "d", "b"));
        assert_eq!(ids, ["d", "b", "c", "a"]);
        assert!(!reorder(&mut ids, "b", "b"));
        assert!(!reorder(&mut ids, "missing", "b"));
    }

    #[test]
    fn empty_filter_words_match_each_state() {
        assert_eq!(Filter::Waiting.empty_words(), "Nothing waits for you");
        assert_eq!(Filter::Running.empty_words(), "Nothing works");
        assert_eq!(Filter::Ready.empty_words(), "Nothing is ready");
    }
}
