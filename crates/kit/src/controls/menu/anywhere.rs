//! A menu that no drawn place holds: a link's in a text, a row's that is gone by then.

use std::collections::HashMap;

use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Pixels, Point,
    Render, WeakEntity, Window, WindowId, div,
};

use super::Menu;
use super::open::{Opener, Place};

#[derive(Default)]
struct Openers(HashMap<WindowId, WeakEntity<Opener>>);

impl Global for Openers {}

struct Layer(Entity<Opener>);

impl Render for Layer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().children(Opener::drawn(&self.0, window, cx))
    }
}

/// Draws what `show_menu` opens in this window; it stands over the pages.
pub fn menu_layer(window: &mut Window, cx: &mut App) -> AnyView {
    let opener = cx.new(|_| Opener::default());
    let openers = &mut cx.default_global::<Openers>().0;
    openers.retain(|_, opener| opener.upgrade().is_some());
    openers.insert(window.window_handle().window_id(), opener.downgrade());
    cx.new(|cx| {
        cx.observe(&opener, |_, _, cx| cx.notify()).detach();
        Layer(opener)
    })
    .into()
}

/// Opens `menu` at a point of the window.
pub fn show_menu(menu: Menu, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let opener = cx.default_global::<Openers>().0.get(&id).cloned();
    if let Some(opener) = opener.and_then(|o| o.upgrade()) {
        opener.update(cx, |o, cx| o.show(menu, Place::At(at), window, cx));
    }
}
