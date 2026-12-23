//! Runtime element bounds registry for overlays (such as the guided tour) that position against
//! real UI controls in both release and test builds.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::{
    App, Bounds, ElementId, Global, Hitbox, HitboxBehavior, IntoElement, Pixels, SharedString,
    Styled, Window, WindowId, canvas, px,
};

type Key = (WindowId, SharedString);

#[derive(Default)]
struct Anchors(Rc<RefCell<HashMap<Key, Weak<Anchor>>>>);

impl Global for Anchors {}

struct Anchor {
    key: Key,
    registry: Rc<RefCell<HashMap<Key, Weak<Anchor>>>>,
    hitbox: Hitbox,
}

impl Drop for Anchor {
    fn drop(&mut self) {
        let mut map = self.registry.borrow_mut();
        if map.get(&self.key).is_some_and(|w| w.strong_count() == 0) {
            map.remove(&self.key);
        }
    }
}

/// Zero-layout child that records its parent's clipped screen bounds under `id` while mounted.
pub fn anchor(id: impl Into<SharedString>) -> impl IntoElement {
    let id = id.into();
    canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, w, cx| {
            w.with_global_id(
                ElementId::Name(format!("ui-anchor.{id}").into()),
                |gid, w| {
                    let key = (w.window_handle().window_id(), id.clone());
                    let registry = cx.default_global::<Anchors>().0.clone();
                    let entry = Rc::new(Anchor {
                        key: key.clone(),
                        registry: registry.clone(),
                        hitbox,
                    });
                    registry.borrow_mut().insert(key, Rc::downgrade(&entry));
                    // Cached views keep element state across paints; unmounted ones drop it.
                    w.with_element_state::<Rc<Anchor>, _>(gid, |_, _| ((), entry));
                },
            );
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Visible, clipped bounds of the mounted anchor `id` in `window`, if any.
pub fn bounds(id: &str, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    let entry = cx
        .try_global::<Anchors>()?
        .0
        .borrow()
        .get(&(window.window_handle().window_id(), id.to_owned().into()))
        .and_then(Weak::upgrade)?;
    let visible = entry
        .hitbox
        .bounds
        .intersect(&entry.hitbox.content_mask.bounds)
        .intersect(&Bounds::new(Default::default(), window.viewport_size()));
    (visible.size.width > px(0.) && visible.size.height > px(0.)).then_some(visible)
}
