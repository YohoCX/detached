//! What an action puts over the window for a while: a floating page, a chooser, a sheet.

use std::collections::HashMap;

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EntityId, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription,
    WeakEntity, Window, WindowId, deferred, div,
};

use kernel::calls::ScopeId;
use kernel::workspace::Workspace;

use crate::dock::{focus_blocked, register_focus_blocker};
use crate::pages::{self, OverHost, Page};

/// Pages of plain rows; the others draw only what is in view and need all the room.
const FITS: [&str; 4] = [pages::USAGE, pages::PROCESSES, pages::PORTS, pages::DOCS];

/// Sheets that ask about the workspace they were opened in, and go with it.
const OF_WORKSPACE: [&str; 4] = [
    "today.branch.sheet",
    "council.form.sheet",
    "branches.picker",
    "branches.new",
];

/// One thing in the peek; `page` is its own page, when it has one.
struct Shown {
    page: Option<Page>,
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
}

/// One item looked at over the page, and those it was reached from.
struct Peek {
    /// The last one is in sight; there is always one.
    stack: Vec<Shown>,
    /// The mission it was opened in.
    of: (ScopeId, String),
    own: FocusHandle,
}

fn mission(cx: &App) -> (ScopeId, String) {
    let w = Workspace::get(cx);
    (w.scope().id().clone(), w.session_id().to_owned())
}

impl Peek {
    fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.top_focus(), cx);
    }

    fn top_focus(&self) -> FocusHandle {
        let top = self.stack.last().and_then(|top| top.focus.clone());
        top.unwrap_or_else(|| self.own.clone())
    }

    fn pop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.stack.len() < 2 {
            return false;
        }
        self.stack.pop();
        self.focus(window, cx);
        cx.defer(pages::sync_seen);
        cx.notify();
        true
    }
}

fn open_as_page(page: Page, window: &mut Window, cx: &mut App) {
    pages::open_page(page, window, cx);
    window.blur(cx);
    window.on_next_frame(|w, cx| {
        let id = pages::current(w, cx).id;
        if let Some(view) = pages::view(w, cx)
            && let Some(focus) = pages::focus_of(&id, &view, cx)
        {
            w.focus(&focus, cx);
        }
    });
}

impl Render for Peek {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(top) = self.stack.last() else {
            return div().into_any_element();
        };
        let body = div()
            .size_full()
            .track_focus(&self.own)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "left"
                    && !e.keystroke.modifiers.modified()
                    && !window.context_stack().iter().any(|c| c.contains("Input"))
                    && this.pop(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(top.view.clone());
        let mut over = kit::patterns::over("page.over", top.title.clone(), close_over)
            .first(Some(self.top_focus()))
            .fits(top.page.as_ref().is_some_and(|p| FITS.contains(&&*p.id)))
            .body(body);
        if let Some(page) = top.page.clone() {
            over = over.as_page(move |w, cx| open_as_page(page.clone(), w, cx));
        }
        if self.stack.len() > 1 {
            let this = cx.entity();
            over = over.back(move |w, cx| {
                this.update(cx, |this, cx| {
                    this.pop(w, cx);
                });
            });
        }
        over.into_any_element()
    }
}

struct Float {
    peek: Option<Entity<Peek>>,
    shown: Option<(&'static str, AnyView)>,
    /// The workspace it was opened in.
    of: Option<ScopeId>,
    /// What is chosen for the sheet under it.
    over: Option<AnyView>,
    _missions: Subscription,
}

#[derive(Default)]
struct Floats {
    windows: HashMap<WindowId, WeakEntity<Float>>,
    others: Vec<fn(&mut App)>,
}

impl Global for Floats {}

pub(crate) fn register(cx: &mut App) {
    register_focus_blocker(cx, "window.float", is_covered);
    pages::set_over_host(
        cx,
        OverHost {
            show: show_over,
            push: push_over,
            up: |id, cx| peek_in(id, cx).is_some(),
            pop: pop_over,
            close: close_over,
            shown: shown_over,
            in_sight: super::in_sight,
        },
    );
    super::overlay(cx, kit::controls::menu_layer);
    super::overlay(cx, |window, cx| {
        let float = cx.new(|cx| Float {
            peek: None,
            shown: None,
            of: None,
            over: None,
            _missions: Workspace::observe(cx, |float: &mut Float, cx| {
                if let Some(peek) = &float.peek
                    && peek.read(cx).of != mission(cx)
                {
                    (float.peek, float.over) = (None, None);
                    cx.defer(pages::sync_seen);
                    cx.notify();
                }
                let is_here = |name| {
                    !OF_WORKSPACE.contains(&name)
                        || float.of.as_ref() == Some(Workspace::get(cx).scope().id())
                };
                if float.shown.as_ref().is_some_and(|(name, _)| !is_here(name)) {
                    (float.shown, float.over) = (None, None);
                    cx.notify();
                }
            }),
        });
        let id = window.window_handle().window_id();
        let floats = cx.default_global::<Floats>();
        floats.windows.insert(id, float.downgrade());
        float.into()
    });
}

impl Render for Float {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Settings let the ground through, and a sheet stands in the place of the peek it came from.
        let peek =
            (self.peek.clone()).filter(|_| self.shown.is_none() && !super::covered(window, cx));
        div()
            .children(peek)
            .children(self.shown.as_ref().map(|(_, view)| view.clone()))
            // A sheet inside the peek is a layer deeper than the peek, and this goes over both.
            .children(self.over.clone().map(|over| deferred(deferred(over))))
    }
}

fn of(window: &Window, cx: &App) -> Option<Entity<Float>> {
    of_id(window.window_handle().window_id(), cx)
}

fn of_id(id: WindowId, cx: &App) -> Option<Entity<Float>> {
    cx.try_global::<Floats>()?.windows.get(&id)?.upgrade()
}

fn set(view: Option<(&'static str, AnyView)>, window: &Window, cx: &mut App) {
    if let Some(float) = of(window, cx) {
        float.update(cx, |float, cx| {
            (float.shown, float.over) = (view, None);
            float.of = Some(Workspace::get(cx).scope().id().clone());
            cx.notify();
        });
    }
}

fn close_others(cx: &mut App) {
    for close in cx.default_global::<Floats>().others.clone() {
        close(cx);
    }
}

fn show_over(
    page: Page,
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    close_others(cx);
    let Some(float) = of(window, cx) else {
        return;
    };
    let shown = Shown {
        page: Some(page),
        title,
        view,
        focus,
    };
    float.update(cx, |float, _| (float.shown, float.over) = (None, None));
    put(float, shown, false, window, cx);
    pages::sync_seen(cx);
}

/// `shown` after what the peek has, or in its place.
fn put(float: Entity<Float>, shown: Shown, after: bool, window: &mut Window, cx: &mut App) {
    let of = mission(cx);
    if let Some(peek) = float.read(cx).peek.clone() {
        peek.update(cx, |peek, cx| {
            if !after {
                peek.stack.clear();
            }
            peek.stack.push(shown);
            peek.of = of;
            peek.focus(window, cx);
            cx.notify();
        });
        return float.update(cx, |_, cx| cx.notify());
    }
    let peek = cx.new(|cx| Peek {
        stack: vec![shown],
        of,
        own: cx.focus_handle(),
    });
    float.update(cx, |float, cx| {
        float.peek = Some(peek);
        cx.notify();
    });
}

fn push_over(
    page: Option<Page>,
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(float) = of(window, cx) else {
        return;
    };
    let shown = Shown {
        page,
        title,
        view,
        focus,
    };
    put(float, shown, true, window, cx);
    pages::sync_seen(cx);
}

fn peek_in(id: WindowId, cx: &App) -> Option<Entity<Peek>> {
    of_id(id, cx)?.read(cx).peek.clone()
}

/// The item looked at over the page.
pub(super) fn peeked(id: WindowId, cx: &App) -> Option<EntityId> {
    let peek = peek_in(id, cx)?;
    Some(peek.read(cx).stack.last()?.view.entity_id())
}

/// The sheet and what is chosen for it.
pub(super) fn sheets(id: WindowId, cx: &App) -> Vec<EntityId> {
    let Some(float) = of_id(id, cx) else {
        return vec![];
    };
    let float = float.read(cx);
    let shown = float.shown.iter().map(|(_, view)| view);
    shown.chain(&float.over).map(AnyView::entity_id).collect()
}

/// The sheet of this window.
pub(crate) fn sheet_in(window: &Window, cx: &App) -> Option<EntityId> {
    let float = of(window, cx)?;
    Some(float.read(cx).shown.as_ref()?.1.entity_id())
}

fn pop_over(window: &mut Window, cx: &mut App) -> bool {
    let popped = peek_in(window.window_handle().window_id(), cx)
        .is_some_and(|peek| peek.update(cx, |peek, cx| peek.pop(window, cx)));
    if popped {
        pages::sync_seen(cx);
    }
    popped
}

fn close_over(window: &mut Window, cx: &mut App) {
    if let Some(float) = of(window, cx)
        && float.read(cx).peek.is_some()
    {
        float.update(cx, |float, cx| {
            (float.peek, float.over) = (None, None);
            cx.notify();
        });
        pages::sync_seen(cx);
    }
}

fn shown_over(id: WindowId, cx: &App) -> Option<Page> {
    peek_in(id, cx)?.read(cx).stack.first()?.page.clone()
}

/// `close` takes away what stands in the same place and is not shown by [`float`].
pub(crate) fn gives_way(close: fn(&mut App), cx: &mut App) {
    cx.default_global::<Floats>().others.push(close);
}

/// Shows `view` over the window in the place of what is there; `name` is what [`afloat`] answers.
pub(crate) fn float(
    name: &'static str,
    view: impl Into<AnyView>,
    window: &mut Window,
    cx: &mut App,
) {
    close_others(cx);
    set(Some((name, view.into())), window, cx);
}

pub(crate) fn sink(window: &Window, cx: &mut App) {
    set(None, window, cx);
}

/// Takes the sheet `view` away; false when it is not there any more.
pub(crate) fn sink_it(view: EntityId, window: &Window, cx: &mut App) -> bool {
    let there = sheet_in(window, cx) == Some(view);
    if there {
        sink(window, cx);
    }
    there
}

/// Shows `view` over the sheet that asks for it, which stays as it is.
pub(crate) fn float_over(view: impl Into<AnyView>, window: &mut Window, cx: &mut App) {
    close_others(cx);
    set_over(Some(view.into()), window, cx);
}

pub(crate) fn sink_over(window: &mut Window, cx: &mut App) {
    set_over(None, window, cx);
}

fn set_over(view: Option<AnyView>, window: &Window, cx: &mut App) {
    if let Some(float) = of(window, cx) {
        float.update(cx, |float, cx| {
            float.over = view;
            cx.notify();
        });
    }
}

/// Takes away the palette and what floats.
pub(crate) fn clear(window: &Window, cx: &mut App) {
    close_others(cx);
    sink(window, cx);
}

pub(crate) fn afloat(window: &Window, cx: &App) -> Option<&'static str> {
    Some(of(window, cx)?.read(cx).shown.as_ref()?.0)
}

/// Whether the sheet `name` stands in some window.
pub(crate) fn is_afloat(name: &str, cx: &App) -> bool {
    let mut floats = cx
        .windows()
        .into_iter()
        .filter_map(|w| of_id(w.window_id(), cx));
    floats.any(|float| float.read(cx).shown.as_ref().is_some_and(|s| s.0 == name))
}

pub(super) fn blocked(cx: &App) -> bool {
    focus_blocked(cx)
}

fn is_covered(cx: &App) -> bool {
    let Some(window) = kernel::workspace::window(cx) else {
        return false;
    };
    if super::covered_in(window, cx) {
        return true;
    }
    let floats = cx.try_global::<Floats>();
    let float = floats.and_then(|f| f.windows.get(&window)?.upgrade());
    float.is_some_and(|float| {
        let float = float.read(cx);
        float.shown.is_some() || float.over.is_some() || float.peek.is_some()
    })
}
