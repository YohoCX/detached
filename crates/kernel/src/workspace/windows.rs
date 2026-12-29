//! The windows, each with the workspace it has open.

use gpui::{App, AppContext, Context, Entity, Global, Subscription, WindowId};
use serde::{Serialize, de::DeserializeOwned};

use super::{CURRENT, Event, Source, Sources, View, Workspace};
use crate::calls::{Scope, ScopeId};
use crate::settings::Settings;
use crate::ui_state;

/// The slots of the windows that are open.
const OPEN: &str = "window.open";
/// The workspace of another machine that a window is on.
const AWAY: &str = "workspace.away";

struct Windows {
    /// The one last in front comes first. One stays when no window is open, for the next to take.
    list: Vec<(Option<WindowId>, Entity<Workspace>)>,
    sources: Entity<Sources>,
    last: Vec<(usize, Option<ScopeId>)>,
}

impl Global for Windows {}

pub(super) fn init(cx: &mut App) {
    let none = Scope::local(String::new());
    let sources = [(none.id().clone(), Source::new(none))].into();
    let sources = cx.new(|_| Sources(sources));
    let slots: Vec<usize> = ui_state::get(OPEN, cx).unwrap_or_default();
    let away = |slot| ui_state::get(&key_of(AWAY, slot), cx);
    let last: Vec<_> = slots.into_iter().map(|slot| (slot, away(slot))).collect();
    let front = last.first().map_or(0, |(slot, _)| *slot);
    cx.set_global(Windows {
        list: vec![],
        sources,
        last,
    });
    add(front, None, cx);
}

/// The windows of the last quit, the one in front first, each with the workspace of another
/// machine it was on. They are read at the start, as the first window soon has a workspace of this
/// computer, and given once.
pub fn last(cx: &mut App) -> Vec<(usize, Option<ScopeId>)> {
    std::mem::take(&mut cx.global_mut::<Windows>().last)
}

/// The slot of the next window: what it keeps, as its place, is there from the last time.
pub fn free_slot(cx: &App) -> usize {
    let list = &cx.global::<Windows>().list;
    (0..)
        .find(|slot| list.iter().all(|(_, w)| w.read(cx).slot != *slot))
        .expect("fewer windows than numbers")
}

/// The first window has the plain key, where an older version finds it.
fn key_of(key: &str, slot: usize) -> String {
    if slot == 0 {
        return key.into();
    }
    format!("{key}@{}", slot + 1)
}

/// Readies the workspace that the next window to open takes: `open`, else the one it had, else one
/// that is free.
pub fn prepare(slot: usize, open: Option<Scope>, cx: &mut App) {
    let window = add(slot, open, cx);
    let needs_relist = {
        let w = window.read(cx);
        w.active.workspace.is_empty()
            || w.local.workspace.is_empty()
            || !w.view(cx).loaded_in(&w.local)
    };
    if needs_relist {
        crate::invalidate::relist(cx);
    }
}

fn add(slot: usize, open: Option<Scope>, cx: &mut App) -> Entity<Workspace> {
    let sources = Workspace::sources(cx);
    let none = ScopeId::local(String::new());
    let taken = |id: &ScopeId| Workspace::entities(cx).iter().any(|w| w.read(cx).has(id));
    let last = || ui_state::get::<String>(&key_of(CURRENT, slot), cx).map(Scope::local);
    let open = open.or_else(|| last().filter(|last| !taken(last.id())));
    let mut window = Workspace {
        slot,
        sources: sources.clone(),
        active: none.clone(),
        local: none,
        to: None,
        reveal: None,
    };
    match open {
        None => {}
        Some(open) if open.id().is_local() => {
            let id = open.id();
            if sources.read(cx).0.get(id).is_some_and(|s| s.loaded) {
                window.active = id.clone();
                window.local = id.clone();
                window.remember(cx);
            } else {
                window.to = Some(id.workspace.clone());
            }
        }
        Some(open) => {
            window.active = open.id().clone();
            let known = |id: &ScopeId| {
                !Settings::ready(cx)
                    || Settings::get(cx)
                        .workspaces
                        .iter()
                        .any(|w| w.id == id.workspace)
            };
            let fallback = || {
                let all = &Settings::get(cx).workspaces;
                let is_free =
                    |w: &detached_core::settings::Workspace| !taken(&ScopeId::local(w.id.clone()));
                all.iter()
                    .filter(|w| is_free(w))
                    .find(|w| w.active)
                    .or_else(|| all.iter().find(|w| is_free(w)))
                    .or_else(|| all.first())
                    .map(|w| ScopeId::local(w.id.clone()))
            };
            window.local = last()
                .map(|s| s.id().clone())
                .filter(|id| !id.workspace.is_empty() && known(id) && !taken(id))
                .or_else(fallback)
                .unwrap_or_else(|| ScopeId::local(String::new()));
            window.remember(cx);
            sources.update(cx, |s, _| _ = s.ensure(open));
        }
    }
    let window = cx.new(|_| window);
    cx.observe(&window, |_, cx| _ = cx.global_mut::<Windows>())
        .detach();
    cx.global_mut::<Windows>().list.push((None, window.clone()));
    window
}

/// `window` takes the workspace that waits for one.
pub fn attach(window: WindowId, cx: &mut App) {
    let list = &mut cx.global_mut::<Windows>().list;
    if let Some(at) = list.iter().position(|(id, _)| id.is_none()) {
        let (_, workspace) = list.remove(at);
        list.insert(0, (Some(window), workspace));
    }
    remember(cx);
}

/// The window that was to take the workspace did not open.
pub fn give_up(cx: &mut App) {
    let list = &mut cx.global_mut::<Windows>().list;
    if list.iter().any(|w| w.0.is_some()) {
        list.retain(|w| w.0.is_some());
    }
}

/// `key` as the window that opens next keeps it.
pub fn key_of_next(key: &str, cx: &App) -> String {
    let next = cx.global::<Windows>().list.iter().find(|w| w.0.is_none());
    next.map_or(key.into(), |(_, w)| key_of(key, w.read(cx).slot))
}

/// What the window at hand keeps under `key`; at first that is what the first window has.
pub fn kept<T: DeserializeOwned>(key: &str, cx: &App) -> Option<T> {
    let own = own_key(key, cx);
    let has_own = ui_state::value(&own, cx).is_some();
    ui_state::get(if has_own { &own } else { key }, cx)
}

pub fn keep(key: &str, value: impl Serialize, cx: &mut App) {
    let own = own_key(key, cx);
    if own == key {
        // The others go on with what they took from the first window; null is for "not set".
        let before = ui_state::value(key, cx).cloned();
        for w in Workspace::entities(cx) {
            let theirs = key_of(key, w.read(cx).slot);
            if ui_state::value(&theirs, cx).is_none() {
                ui_state::set(&theirs, &before, cx);
            }
        }
    }
    ui_state::set(&own, value, cx);
}

/// `key` as the window at hand keeps it.
pub fn own_key(key: &str, cx: &App) -> String {
    key_of(key, here(cx).map_or(0, |(_, w)| w.read(cx).slot))
}

/// The window at hand, else the one last in front; none while no window is open.
pub fn window(cx: &App) -> Option<WindowId> {
    here(cx)?.0
}

/// The open windows, the one last in front first.
pub fn windows(cx: &App) -> Vec<WindowId> {
    let windows = cx.try_global::<Windows>().into_iter();
    windows.flat_map(|w| &w.list).filter_map(|w| w.0).collect()
}

/// Whether the window at hand is the one last in front, where what concerns all of them is said.
pub fn in_front(cx: &App) -> bool {
    windows(cx).first().copied() == window(cx)
}

fn here(cx: &App) -> Option<&(Option<WindowId>, Entity<Workspace>)> {
    let list = &cx.try_global::<Windows>()?.list;
    let at = cx.window_at_hand();
    let here = at.and_then(|_| list.iter().find(|w| w.0 == at));
    here.or(list.first())
}

/// Whether another one was in front before.
pub fn came_forward(window: WindowId, cx: &mut App) -> bool {
    let list = &cx.global::<Windows>().list;
    let Some(at @ 1..) = list.iter().position(|(id, _)| *id == Some(window)) else {
        return false;
    };
    cx.global_mut::<Windows>().list[..=at].rotate_right(1);
    remember(cx);
    true
}

pub fn closed(window: WindowId, cx: &mut App) {
    let list = &mut cx.global_mut::<Windows>().list;
    let Some(at) = list.iter().position(|(id, _)| *id == Some(window)) else {
        return;
    };
    if list.len() == 1 {
        list[0].0 = None;
    } else {
        list.remove(at);
        remember(cx);
    }
}

fn remember(cx: &mut App) {
    let list = &cx.global::<Windows>().list;
    let slots: Vec<_> = list.iter().map(|(_, w)| w.read(cx).slot).collect();
    ui_state::set(OPEN, slots, cx);
}

/// Calls `f` when the workspace of any window changes, and when a window opens or closes.
pub fn observe_all(cx: &mut App, f: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Windows>(f)
}

/// `scope` changed: the window that shows it hears so.
pub(super) fn tell(scope: &ScopeId, event: Option<Event>, cx: &mut App) {
    let scope = scope.clone();
    cx.defer(move |cx| {
        Workspace::update_showing(&scope, cx, |_, cx| {
            if let Some(event) = event {
                cx.emit(event);
            }
            cx.notify();
        });
    });
}

impl Workspace {
    /// That of the window at hand; without one, of the window last in front.
    pub fn global(cx: &App) -> Entity<Workspace> {
        here(cx).expect("the kernel is up").1.clone()
    }

    pub fn get(cx: &App) -> View<'_> {
        Self::try_get(cx).expect("the kernel is up")
    }

    pub(crate) fn try_get(cx: &App) -> Option<View<'_>> {
        Some(here(cx)?.1.read(cx).view(cx))
    }

    /// Those of all windows, the one last in front first.
    pub fn all(cx: &App) -> impl Iterator<Item = View<'_>> {
        let list = &cx.global::<Windows>().list;
        list.iter().map(|(_, w)| w.read(cx).view(cx))
    }

    pub(crate) fn entities(cx: &App) -> Vec<Entity<Workspace>> {
        let list = &cx.global::<Windows>().list;
        list.iter().map(|(_, w)| w.clone()).collect()
    }

    pub(crate) fn sources(cx: &App) -> Entity<Sources> {
        cx.global::<Windows>().sources.clone()
    }

    /// Draws the windows of `which` anew.
    pub(crate) fn redraw(cx: &mut App, which: impl Fn(View) -> bool) {
        for w in Self::entities(cx) {
            if which(w.read(cx).view(cx)) {
                w.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// The workspace of this computer that the window at hand goes back to: its last one or the first
    /// that no other window has.
    pub fn home(cx: &App) -> ScopeId {
        let me = Self::global(cx);
        let last = Some(me.read(cx).local.clone()).filter(|id| !id.workspace.is_empty());
        let all = Settings::get(cx).workspaces.iter();
        let mut all = last
            .into_iter()
            .chain(all.map(|w| ScopeId::local(w.id.clone())));
        let free = |id: &ScopeId| {
            let taken = |w: &Entity<Self>| *w != me && w.read(cx).has(id);
            !Self::entities(cx).iter().any(taken)
        };
        (all.clone().find(free).or(all.next())).unwrap_or_else(|| ScopeId::local(String::new()))
    }

    /// The window that has `scope` on screen or is about to.
    pub fn window_of(scope: &ScopeId, cx: &App) -> Option<WindowId> {
        let list = &cx.global::<Windows>().list;
        list.iter().find(|(_, w)| w.read(cx).has(scope))?.0
    }

    pub(super) fn update_showing(
        scope: &ScopeId,
        cx: &mut App,
        f: impl FnOnce(&mut Workspace, &mut Context<Workspace>),
    ) {
        let all = Self::entities(cx);
        if let Some(w) = all.iter().find(|w| w.read(cx).active == *scope) {
            w.update(cx, f);
        }
    }

    fn has(&self, scope: &ScopeId) -> bool {
        self.active == *scope || scope.is_local() && self.to.as_ref() == Some(&scope.workspace)
    }

    /// The other window that has `scope`.
    pub(super) fn other_with(&self, scope: &ScopeId, cx: &Context<Self>) -> Option<Entity<Self>> {
        let list = &cx.global::<Windows>().list;
        let mut others = list.iter().filter(|(_, w)| w.entity_id() != cx.entity_id());
        others
            .find(|(_, w)| w.read(cx).has(scope))
            .map(|(_, w)| w.clone())
    }

    pub(super) fn remember(&self, cx: &mut App) {
        if !self.local.workspace.is_empty() {
            ui_state::set(&key_of(CURRENT, self.slot), &self.local.workspace, cx);
        }
        let away = key_of(AWAY, self.slot);
        match self.active.is_local() {
            true => ui_state::remove(&away, cx),
            false => ui_state::set(&away, &self.active, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        App, AppContext, BorrowAppContext, Global, TestAppContext, VisualContext, WindowId,
    };

    struct Told;

    impl Global for Told {}

    #[gpui::test]
    fn what_a_window_begins_runs_as_its_work(cx: &mut TestAppContext) {
        let [first, second] = [(), ()].map(|()| cx.add_empty_window().window_handle());
        type Seen = Vec<(&'static str, Option<WindowId>)>;
        let seen: Rc<RefCell<Seen>> = Rc::default();
        let note = |what: &'static str| {
            let seen = seen.clone();
            move |cx: &App| seen.borrow_mut().push((what, cx.window_at_hand()))
        };
        let subject = cx.update(|cx| {
            cx.set_global(Told);
            assert_eq!(cx.window_at_hand(), None);
            cx.new(|_| ())
        });
        cx.update_window(first, |_, _, cx| {
            assert_eq!(cx.window_at_hand(), Some(first.window_id()));
            let [observed, told, deferred, task] = ["observe", "global", "defer", "task"].map(note);
            cx.observe(&subject, move |_, cx| observed(cx)).detach();
            cx.observe_global::<Told>(move |cx| told(cx)).detach();
            cx.defer(move |cx| deferred(cx));
            cx.spawn(async move |cx| cx.update(|cx| cx.defer(move |cx| task(cx))))
                .detach();
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(second, |_, _, cx| {
            subject.update(cx, |_, cx| cx.notify());
            cx.update_global::<Told, _>(|_, _| ());
            assert_eq!(cx.window_at_hand(), Some(second.window_id()));
        })
        .unwrap();
        let first = Some(first.window_id());
        let all = ["defer", "task", "observe", "global"].map(|what| (what, first));
        assert_eq!(*seen.borrow(), all);
    }
}
