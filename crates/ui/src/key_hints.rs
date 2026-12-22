use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui_kit::base::{Button, TestSupportExt, actions::SelectDown};
use gpui_kit::component::{
    Selectable,
    checkbox::Checkbox,
    select::{Select, SelectDelegate, SelectItem, SelectState},
};
use gpui_kit::{
    App, Bounds, ClickEvent, Div, Element, Entity, FocusHandle, Focusable, Global, GlobalElementId,
    Hitbox, HitboxBehavior, InteractiveElement, KeyboardClickEvent, Keystroke, Modifiers,
    ParentElement, Pixels, Point, Role, ScrollEvent, Stateful, StatefulInteractiveElement, Styled,
    Window, WindowId, accesskit, canvas, deferred, div, point, prelude::FluentBuilder, px,
};

use crate as ui;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type TargetId = (WindowId, GlobalElementId);

#[derive(Default)]
struct Targets(Rc<RefCell<HashMap<TargetId, Weak<Target>>>>);

impl Global for Targets {}

struct Target {
    id: TargetId,
    registry: Targets,
    hitbox: Hitbox,
    click: Click,
    name: Option<String>,
}

impl Drop for Target {
    fn drop(&mut self) {
        let mut targets = self.registry.0.borrow_mut();
        if targets
            .get(&self.id)
            .is_some_and(|target| target.strong_count() == 0)
        {
            targets.remove(&self.id);
        }
    }
}

impl Target {
    fn visible(&self, window: &Window) -> Option<(Bounds<Pixels>, Point<Pixels>)> {
        let bounds = self
            .hitbox
            .bounds
            .intersect(&self.hitbox.content_mask.bounds)
            .intersect(&Bounds::new(Default::default(), window.viewport_size()));
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        let center = bounds.center();
        let inset = point(bounds.size.width / 8., bounds.size.height / 8.);
        [
            center,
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

pub fn label(index: usize) -> Option<String> {
    let letter = |i| char::from(b'a' + i as u8);
    (index < 26 * 26).then(|| format!("{}{}", letter(index % 26), letter(index / 26)))
}

pub trait HintClick: Element + StatefulInteractiveElement + ParentElement {
    fn on_hint_click(self, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let mut node = accesskit::Node::new(self.a11y_role().unwrap_or(Role::Unknown));
        self.write_a11y_info(&mut node);
        let click: Click = Rc::new(click);
        let handler = click.clone();
        self.on_click(move |e, w, cx| handler(e, w, cx))
            .child(target(click, node.label().map(String::from)))
    }
}

impl<E: Element + StatefulInteractiveElement + ParentElement> HintClick for E {}

pub fn hint_button(
    button: Button,
    name: &str,
    enabled: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    if !enabled {
        return button;
    }
    let click: Click = Rc::new(click);
    let handler = click.clone();
    button
        .on_click(move |e, w, cx| handler(e, w, cx))
        .child(target(click, Some(name.into())))
}

pub fn hint_select<D: SelectDelegate + 'static>(
    select: Select<D>,
    state: &Entity<SelectState<D>>,
) -> Stateful<Div>
where
    <D::Item as SelectItem>::Value: Clone + PartialEq,
{
    let state = state.clone();
    div()
        .id(("key-hint.select", state.entity_id()))
        .child(select)
        .child(target(
            Rc::new(move |_, w, cx| {
                state.focus_handle(cx).focus(w, cx);
                w.dispatch_action(Box::new(SelectDown), cx);
            }),
            None,
        ))
}

pub trait HintChange {
    fn on_hint_change(
        self,
        enabled: bool,
        change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self;
}

impl HintChange for Checkbox {
    fn on_hint_change(
        self,
        enabled: bool,
        change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        let next = !self.is_selected();
        let change = Rc::new(change);
        let handler = change.clone();
        let checkbox = self.on_change(move |on, w, cx| handler(on, w, cx));
        if enabled {
            checkbox.child(target(Rc::new(move |_, w, cx| change(&next, w, cx)), None))
        } else {
            checkbox
        }
    }
}

/// Over a control that has no labels of its own; its parent is `relative`.
pub fn over(
    name: impl Into<String>,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl gpui_kit::IntoElement {
    target(Rc::new(click), Some(name.into()))
}

fn target(click: Click, name: Option<String>) -> impl gpui_kit::IntoElement {
    canvas(
        |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, w, cx| {
            w.with_global_id("key-hint-target".into(), |id, w| {
                let key = (w.window_handle().window_id(), id.clone());
                let registry = cx.default_global::<Targets>();
                let entry = Rc::new(Target {
                    id: key.clone(),
                    registry: Targets(registry.0.clone()),
                    hitbox,
                    click,
                    name,
                });
                registry.0.borrow_mut().insert(key, Rc::downgrade(&entry));
                // Cached views keep element state across paints.
                w.with_element_state::<Rc<Target>, _>(id, |_, _| ((), entry));
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

struct Label {
    code: String,
    target: TargetId,
    visible: (Bounds<Pixels>, Point<Pixels>),
    name: Option<String>,
}

#[derive(Default)]
pub struct Labels {
    labels: Vec<Label>,
    first: Option<char>,
    focus: Option<FocusHandle>,
}

impl Labels {
    pub fn is_open(&self) -> bool {
        !self.labels.is_empty()
    }

    pub fn open(&mut self, window: &Window, cx: &mut App) {
        self.clear(cx);
        let Some(registry) = cx.try_global::<Targets>() else {
            return;
        };
        let window_id = window.window_handle().window_id();
        let mut targets: Vec<_> = registry
            .0
            .borrow()
            .iter()
            .filter(|((id, _), _)| *id == window_id)
            .filter_map(|(id, target)| {
                let target = target.upgrade()?;
                Some((id.clone(), target.visible(window)?, target.name.clone()))
            })
            .collect();
        targets.sort_by_cached_key(|(id, (bounds, _), _)| {
            (bounds.top(), bounds.left(), format!("{:?}", id.1))
        });
        self.labels = targets
            .into_iter()
            .zip((0..).map_while(label))
            .map(|((target, visible, name), code)| Label {
                code,
                target,
                visible,
                name,
            })
            .collect();
        self.focus = window.focused(cx);
        if self.is_open() {
            super::host::set_notice_hint_mode(true, cx);
        }
    }

    pub fn clear(&mut self, cx: &mut App) -> bool {
        let was_open = self.is_open();
        *self = Self::default();
        if was_open {
            super::host::set_notice_hint_mode(false, cx);
        }
        was_open
    }

    pub fn key(&mut self, key: &Keystroke, navigating: bool, window: &mut Window, cx: &mut App) {
        if !self.is_open() {
            return;
        }
        if !navigating || window.focused(cx) != self.focus {
            self.clear(cx);
            window.refresh();
            return;
        }
        if key.is_modifier_key() {
            return;
        }
        if key.modifiers != Modifiers::none() {
            self.clear(cx);
            window.refresh();
            return;
        }

        cx.stop_propagation();
        let mut chars = key.key.chars();
        if let (Some(letter @ 'a'..='z'), None) = (chars.next(), chars.next()) {
            if let Some(first) = self.first {
                let code = format!("{first}{letter}");
                if let Some(label) = self.labels.iter().find(|label| label.code == code) {
                    let (id, visible, name) =
                        (label.target.clone(), label.visible, label.name.clone());
                    window.defer(cx, move |w, cx| {
                        let entry = cx.try_global::<Targets>().and_then(|targets| {
                            targets.0.borrow().get(&id).and_then(Weak::upgrade)
                        });
                        if let Some(entry) = entry
                            && entry.name == name
                            && entry.visible(w) == Some(visible)
                        {
                            (entry.click)(
                                &ClickEvent::Keyboard(KeyboardClickEvent {
                                    bounds: visible.0,
                                    ..Default::default()
                                }),
                                w,
                                cx,
                            );
                        }
                    });
                }
            } else if self
                .labels
                .iter()
                .any(|label| label.code.starts_with(letter))
            {
                self.first = Some(letter);
                window.refresh();
                return;
            }
        }
        self.clear(cx);
        window.refresh();
    }

    pub fn render(
        &mut self,
        window: &Window,
        cx: &mut App,
        on_scroll: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
    ) -> Option<gpui_kit::Deferred> {
        if window.focused(cx) != self.focus {
            self.clear(cx);
        }
        if !self.is_open() {
            return None;
        }
        let scroll = canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                w.on_mouse_event(move |event: &ScrollEvent, phase, w, cx| {
                    if phase.capture() {
                        on_scroll(event, w, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full();
        let viewport = window.viewport_size();
        let badges = self
            .labels
            .iter()
            .filter(|label| self.first.is_none_or(|first| label.code.starts_with(first)))
            .map(|label| {
                let at = label.visible.1;
                let x = (at.x - ui::space::LG).min(viewport.width - ui::space::XXL);
                let y = (at.y - ui::space::MD).min(viewport.height - ui::space::XXL);
                div()
                    .id(format!("key-hint.label.{}", label.code))
                    .test_support()
                    .aria_label(label.code.clone())
                    .when_some(label.name.clone(), |d, name| d.aria_description(name))
                    .absolute()
                    .left(x.max(px(0.)))
                    .top(y.max(px(0.)))
                    .child(ui::kbd(label.code.clone(), cx))
            });
        Some(
            deferred(div().absolute().inset_0().child(scroll).children(badges))
                .with_priority(usize::MAX),
        )
    }
}

/// Actions under one heading of the which-key card: their id, keys and title.
pub struct KeyGroup {
    pub title: &'static str,
    pub keys: Vec<(&'static str, String, &'static str)>,
}

/// The keys that continue the pressed prefix, a column per group.
pub fn which_key(groups: Vec<KeyGroup>, cx: &App) -> Option<gpui_kit::Deferred> {
    if groups.is_empty() {
        return None;
    }
    let row = |(id, keys, title): (&'static str, String, &'static str)| {
        div()
            .id(format!("key-hint.next.{id}"))
            .test_support()
            .aria_label(title)
            .aria_description(keys.clone())
            .flex()
            .items_center()
            .gap(ui::space::SM)
            .h(ui::theme::which_key::row())
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(ui::kbd(keys, cx))
    };
    let column = |group: KeyGroup| {
        div()
            .flex()
            .flex_col()
            .w(ui::theme::which_key::column())
            .min_w_0()
            .child(ui::page::heading(group.title, cx).pb(ui::space::XS))
            .children(group.keys.into_iter().map(row))
    };
    let card = ui::glass(div(), cx)
        .id("key-hint.card")
        .test_support()
        .flex()
        .min_w_0()
        .gap(ui::space::XXL)
        .px(ui::space::XL)
        .py(ui::space::LG)
        .text_size(ui::text::small())
        .text_color(ui::theme(cx).fg)
        .children(groups.into_iter().map(column));
    let hint = div()
        .id("key-hint.which")
        .test_support()
        .absolute()
        .bottom(ui::space::XL)
        .left(ui::space::XL)
        .right(ui::space::XL)
        .flex()
        .justify_center()
        .child(card);
    Some(deferred(hint).with_priority(usize::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_unique_pairs() {
        let labels: std::collections::HashSet<_> = (0..).map_while(label).collect();
        assert_eq!(labels.len(), 26 * 26);
        assert!(labels.contains("aa") && labels.contains("zz"));
        assert!(labels.iter().all(|s| s.len() == 2));
    }
}
