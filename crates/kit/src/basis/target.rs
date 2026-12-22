//! What a key can press: each control says where it is, and labels are drawn over them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::{
    App, Bounds, ClickEvent, Global, GlobalElementId, Hitbox, HitboxBehavior, IntoElement,
    KeyboardClickEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    SharedString, Styled, Window, WindowId, canvas, point, px,
};

/// What a press does where a pointer's press would not do.
pub type Press = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Id = (WindowId, GlobalElementId);

#[derive(Default)]
struct Targets(Rc<RefCell<HashMap<Id, Weak<Target>>>>);

impl Global for Targets {}

struct Target {
    id: Id,
    registry: Targets,
    hitbox: Hitbox,
    press: Option<Press>,
    name: Option<SharedString>,
}

impl Drop for Target {
    fn drop(&mut self) {
        let mut targets = self.registry.0.borrow_mut();
        let gone = |target: &Weak<Target>| target.strong_count() == 0;
        if targets.get(&self.id).is_some_and(gone) {
            targets.remove(&self.id);
        }
    }
}

impl Target {
    /// Its bounds on screen and a point where nothing covers it.
    fn visible(&self, window: &Window) -> Option<(Bounds<Pixels>, Point<Pixels>)> {
        let bounds = self
            .hitbox
            .bounds
            .intersect(&self.hitbox.content_mask.bounds)
            .intersect(&Bounds::new(Default::default(), window.viewport_size()));
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        let inset = point(bounds.size.width / 8., bounds.size.height / 8.);
        [
            bounds.center(),
            bounds.origin + inset,
            bounds.top_right() + point(-inset.x, inset.y),
            bounds.bottom_left() + point(inset.x, -inset.y),
            bounds.bottom_right() - inset,
        ]
        .into_iter()
        .find(|at| self.hitbox.is_hovered_at(*at, window))
        .map(|at| (bounds, at))
    }
}

/// Fills the control it is a child of. Without `press` it is pressed as a pointer would.
pub fn target(press: Option<Press>, name: Option<SharedString>) -> impl IntoElement {
    canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, w, cx| {
            w.with_global_id("key-hint-target".into(), |id, w| {
                let id = (w.window_handle().window_id(), id.clone());
                let registry = cx.default_global::<Targets>();
                let entry = Rc::new(Target {
                    id: id.clone(),
                    registry: Targets(registry.0.clone()),
                    hitbox,
                    press,
                    name,
                });
                let key = id.1.clone();
                registry.0.borrow_mut().insert(id, Rc::downgrade(&entry));
                // Cached views keep element state across paints.
                w.with_element_state::<Rc<Target>, _>(&key, |_, _| ((), entry));
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A target as it was when it was looked for.
#[derive(Clone)]
pub struct Found {
    id: Id,
    pub bounds: Bounds<Pixels>,
    pub at: Point<Pixels>,
    pub name: Option<SharedString>,
}

/// The targets on screen, from the top.
pub fn targets(window: &Window, cx: &App) -> Vec<Found> {
    let Some(registry) = cx.try_global::<Targets>() else {
        return vec![];
    };
    let window_id = window.window_handle().window_id();
    let registry = registry.0.borrow();
    let here = registry.iter().filter(|((id, _), _)| *id == window_id);
    let mut found: Vec<_> = here
        .filter_map(|(id, target)| {
            let target = target.upgrade()?;
            let (bounds, at) = target.visible(window)?;
            Some(Found {
                id: id.clone(),
                bounds,
                at,
                name: target.name.clone(),
            })
        })
        .collect();
    found.sort_by_cached_key(|f| (f.bounds.top(), f.bounds.left(), format!("{:?}", f.id.1)));
    found
}

/// Presses `found`, if it is still what it was.
pub fn press(found: &Found, window: &mut Window, cx: &mut App) {
    let Some(target) = cx
        .try_global::<Targets>()
        .and_then(|targets| targets.0.borrow().get(&found.id).and_then(Weak::upgrade))
    else {
        return;
    };
    if target.name != found.name || target.visible(window) != Some((found.bounds, found.at)) {
        return;
    }
    if let Some(press) = &target.press {
        let event = ClickEvent::Keyboard(KeyboardClickEvent {
            bounds: found.bounds,
            ..Default::default()
        });
        return press(&event, window, cx);
    }
    let down = MouseDownEvent {
        button: MouseButton::Left,
        position: found.at,
        click_count: 1,
        ..Default::default()
    };
    let up = MouseUpEvent {
        button: MouseButton::Left,
        position: found.at,
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
}
