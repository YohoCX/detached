//! What an action puts over the window for a while: a chooser, a sheet. One at a time.

use std::collections::HashMap;

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Render,
    Subscription, Window, WindowId, div,
};

struct Float {
    shown: Option<(&'static str, AnyView)>,
    /// An old sheet that opens takes its place.
    _sheets: Option<Subscription>,
}

#[derive(Default)]
struct Floats {
    windows: HashMap<WindowId, Entity<Float>>,
    others: Vec<fn(&mut App)>,
}

impl Global for Floats {}

pub(crate) fn register(cx: &mut App) {
    crate::dock::register_focus_blocker(cx, "window.float", any_afloat);
    super::overlay(cx, kit::controls::menu_layer);
    super::overlay(cx, |window, cx| {
        let sheets = ui::overlay::of(window, cx);
        let float = cx.new(|cx| Float {
            shown: None,
            _sheets: sheets.map(|sheets| {
                cx.observe(&sheets, |this: &mut Float, sheets, cx| {
                    if this.shown.is_some() && sheets.read(cx).active().is_some() {
                        this.shown = None;
                        cx.notify();
                    }
                })
            }),
        });
        let id = window.window_handle().window_id();
        let floats = cx.default_global::<Floats>();
        floats.windows.insert(id, float.clone());
        float.into()
    });
}

impl Render for Float {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.shown.as_ref().map(|(_, view)| view.clone()))
    }
}

fn of(window: &Window, cx: &App) -> Option<Entity<Float>> {
    let id = window.window_handle().window_id();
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
    ui::overlay::close(window, cx);
    for close in cx.default_global::<Floats>().others.clone() {
        close(cx);
    }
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
        f.windows
            .values()
            .any(|float| float.read(cx).shown.is_some())
    })
}
