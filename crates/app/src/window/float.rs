//! What an action puts over the window for a while: a floating page, a chooser, a sheet.

use std::collections::HashMap;

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Window, WindowId, div,
};

use crate::pages::{self, OverHost, Page};

struct Pushed {
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
}

struct PageOver {
    page: Page,
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    stack: Vec<Pushed>,
    own: FocusHandle,
}

impl PageOver {
    fn top_focus(&self) -> FocusHandle {
        self.stack
            .last()
            .and_then(|top| top.focus.clone())
            .or_else(|| self.stack.is_empty().then(|| self.focus.clone()).flatten())
            .unwrap_or_else(|| self.own.clone())
    }

    fn pop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.stack.pop().is_none() {
            return false;
        }
        window.focus(&self.top_focus(), cx);
        cx.notify();
        true
    }
}

impl Render for PageOver {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, view, has_back) = match self.stack.last() {
            Some(top) => (top.title.clone(), top.view.clone(), true),
            None => (self.title.clone(), self.view.clone(), false),
        };
        let page = self.page.clone();
        let body = div()
            .size_full()
            .track_focus(&self.own)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !this.stack.is_empty()
                    && e.keystroke.key == "left"
                    && !e.keystroke.modifiers.modified()
                    && !window.context_stack().iter().any(|c| c.contains("Input"))
                    && this.pop(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(view);
        let mut over = kit::patterns::over("page.over", title, close_over)
            .first(Some(self.top_focus()))
            .as_page(move |w, cx| {
                pages::open_page(page.clone(), w, cx);
                w.blur(cx);
                w.on_next_frame(|w, cx| {
                    let id = pages::current(w, cx).id;
                    if let Some(view) = pages::view(w, cx)
                        && let Some(focus) = pages::focus_of(&id, &view, cx)
                    {
                        w.focus(&focus, cx);
                    }
                });
            })
            .body(body);
        if has_back {
            let this = cx.entity();
            over = over.back(move |w, cx| {
                this.update(cx, |this, cx| {
                    this.pop(w, cx);
                });
            });
        }
        over
    }
}

struct Float {
    page: Option<Entity<PageOver>>,
    shown: Option<(&'static str, AnyView)>,
}

#[derive(Default)]
struct Floats {
    windows: HashMap<WindowId, Entity<Float>>,
    others: Vec<fn(&mut App)>,
}

impl Global for Floats {}

pub(crate) fn register(cx: &mut App) {
    crate::dock::register_focus_blocker(cx, "window.float", any_afloat);
    pages::set_over_host(
        cx,
        OverHost {
            show: show_over,
            push: push_over,
            pop: pop_over,
            close: close_over,
            shown: shown_over,
        },
    );
    super::overlay(cx, kit::controls::menu_layer);
    super::overlay(cx, |window, cx| {
        let float = cx.new(|_| Float {
            page: None,
            shown: None,
        });
        let id = window.window_handle().window_id();
        let floats = cx.default_global::<Floats>();
        floats.windows.insert(id, float.clone());
        float.into()
    });
}

impl Render for Float {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Settings let the ground through: what they were opened from waits unseen.
        let page = self.page.clone().filter(|_| !super::covered(window, cx));
        div()
            .children(page)
            .children(self.shown.as_ref().map(|(_, view)| view.clone()))
    }
}

fn of(window: &Window, cx: &App) -> Option<Entity<Float>> {
    of_id(window.window_handle().window_id(), cx)
}

fn of_id(id: WindowId, cx: &App) -> Option<Entity<Float>> {
    cx.try_global::<Floats>()?.windows.get(&id).cloned()
}

fn set(view: Option<(&'static str, AnyView)>, window: &Window, cx: &mut App) {
    if let Some(float) = of(window, cx) {
        float.update(cx, |float, cx| {
            float.shown = view;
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
    let existing = float.read(cx).page.clone();
    if let Some(over) = existing {
        float.update(cx, |float, cx| {
            float.shown = None;
            cx.notify();
        });
        over.update(cx, |over, cx| {
            over.page = page;
            over.title = title;
            over.view = view;
            over.focus = focus;
            over.stack.clear();
            window.focus(&over.top_focus(), cx);
            cx.notify();
        });
        return;
    }
    let over = cx.new(|cx| PageOver {
        page,
        title,
        view,
        focus,
        stack: Vec::new(),
        own: cx.focus_handle(),
    });
    float.update(cx, |float, cx| {
        float.shown = None;
        float.page = Some(over);
        cx.notify();
    });
}

fn push_over(
    title: SharedString,
    view: AnyView,
    focus: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(over) = of(window, cx).and_then(|f| f.read(cx).page.clone()) else {
        return;
    };
    over.update(cx, |over, cx| {
        over.stack.push(Pushed { title, view, focus });
        window.focus(&over.top_focus(), cx);
        cx.notify();
    });
}

fn pop_over(window: &mut Window, cx: &mut App) -> bool {
    let Some(over) = of(window, cx).and_then(|f| f.read(cx).page.clone()) else {
        return false;
    };
    over.update(cx, |over, cx| over.pop(window, cx))
}

fn close_over(window: &mut Window, cx: &mut App) {
    if let Some(float) = of(window, cx)
        && float.read(cx).page.is_some()
    {
        float.update(cx, |float, cx| {
            float.page = None;
            cx.notify();
        });
    }
}

fn shown_over(id: WindowId, cx: &App) -> Option<Page> {
    let over = of_id(id, cx)?.read(cx).page.clone()?;
    Some(over.read(cx).page.clone())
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

pub(crate) fn afloat(window: &Window, cx: &App) -> Option<&'static str> {
    Some(of(window, cx)?.read(cx).shown.as_ref()?.0)
}

fn any_afloat(cx: &App) -> bool {
    let floats = cx.try_global::<Floats>();
    floats.is_some_and(|f| {
        f.windows.values().any(|float| {
            let float = float.read(cx);
            float.shown.is_some() || float.page.is_some()
        })
    })
}
