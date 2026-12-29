//! Tells a view whether it is on screen, by its type.

use std::any::TypeId;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{AnyView, App, Context, Global};

type Handler = Rc<dyn Fn(&AnyView, bool, &mut App)>;

#[derive(Default)]
struct Handlers(HashMap<TypeId, Handler>);

impl Global for Handlers {}

/// Registers what `V` does when it comes into sight or leaves it.
pub(crate) fn on<V: 'static>(f: fn(&mut V, bool, &mut Context<V>), cx: &mut App) {
    let run: Handler = Rc::new(move |view: &AnyView, seen: bool, cx: &mut App| {
        if let Ok(view) = view.clone().downcast::<V>() {
            let view = view.downgrade();
            // A view may ask to sync visibility while it is itself being updated.
            cx.defer(move |cx| {
                _ = view.update(cx, |v, cx| f(v, seen, cx));
            });
        }
    });
    cx.default_global::<Handlers>()
        .0
        .insert(TypeId::of::<V>(), run);
}

/// Tells `view` whether it is on screen, once it can be updated: the view itself may be what opens another page.
pub(crate) fn tell(view: &AnyView, seen: bool, cx: &mut App) {
    let handler = cx
        .try_global::<Handlers>()
        .and_then(|h| h.0.get(&view.entity_type()).cloned());
    if let Some(handler) = handler {
        let view = view.clone();
        cx.defer(move |cx| handler(&view, seen, cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext, Empty, IntoElement, Render, TestAppContext, Window};

    use super::*;

    struct Sample {
        seen: bool,
    }

    impl Sample {
        fn set_seen(&mut self, seen: bool, _: &mut Context<Self>) {
            self.seen = seen;
        }
    }

    impl Render for Sample {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    #[gpui_kit::test]
    fn telling_a_view_while_it_updates_does_not_reenter_it(cx: &mut TestAppContext) {
        let view = cx.update(|cx| {
            on::<Sample>(Sample::set_seen, cx);
            cx.new(|_| Sample { seen: true })
        });
        let any: AnyView = view.clone().into();
        cx.update(|cx| view.update(cx, |_, cx| tell(&any, false, cx)));
        assert!(!cx.read(|cx| view.read(cx).seen));
        cx.update(|cx| {
            view.update(cx, |_, cx| {
                tell(&any, false, cx);
                tell(&any, true, cx);
            });
        });
        assert!(cx.read(|cx| view.read(cx).seen));
    }
}
