//! What is open in one place, one of it in sight.

use std::rc::Rc;

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    App, Axis, ClickEvent, ElementId, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, RenderOnce, Role, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{ring_inside, row, small, target, tiny, walks};
use crate::controls::{Menu, context_menu, cross, dot, tip};
use crate::patterns::movable;
use crate::theme::{Tone, colors};
use crate::tokens::{DOT, height, space, width};

type OnTab = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type OnMove = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
type Acts = Rc<dyn Fn(usize, &mut App) -> Menu>;

pub struct Tab {
    id: ElementId,
    title: SharedString,
    file: bool,
    count: Option<usize>,
    dirty: bool,
    passing: bool,
    waits: Option<SharedString>,
    tip: Option<SharedString>,
}

pub fn tab(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Tab {
    Tab {
        id: id.into(),
        title: title.into(),
        file: false,
        count: None,
        dirty: false,
        passing: false,
        waits: None,
        tip: None,
    }
}

impl Tab {
    /// The title is the name of a file: cut in the middle, so that its end tells it apart.
    pub fn file(mut self) -> Self {
        self.file = true;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// It has changes that are not saved.
    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    /// The next thing looked at takes its place, unless it is kept.
    pub fn passing(mut self, passing: bool) -> Self {
        self.passing = passing;
        self
    }

    /// Something in it waits for the person, and why.
    pub fn waits(mut self, why: Option<impl Into<SharedString>>) -> Self {
        self.waits = why.map(Into::into);
        self
    }

    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
}

#[derive(IntoElement)]
pub struct Tabs {
    id: ElementId,
    tabs: Vec<Tab>,
    picked: usize,
    fit: bool,
    on_pick: OnTab,
    on_close: Option<OnTab>,
    on_again: Option<OnTab>,
    on_move: Option<OnMove>,
    menu: Option<Acts>,
}

/// The cross of a tab is `("close", n)`.
pub fn tabs(id: impl Into<ElementId>, tabs: impl IntoIterator<Item = Tab>) -> Tabs {
    Tabs {
        id: id.into(),
        tabs: tabs.into_iter().collect(),
        picked: 0,
        fit: false,
        on_pick: Rc::new(|_, _, _| {}),
        on_close: None,
        on_again: None,
        on_move: None,
        menu: None,
    }
}

impl Tabs {
    pub fn picked(mut self, n: usize) -> Self {
        self.picked = n;
        self
    }

    /// Names are cut before a tab leaves the strip.
    pub fn fit(mut self) -> Self {
        self.fit = true;
        self
    }

    pub fn on_pick(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Rc::new(f);
        self
    }

    /// Lets tabs be closed, by the cross or by Delete.
    pub fn on_close(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    /// A second click on a tab, which keeps a passing one.
    pub fn on_again(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_again = Some(Rc::new(f));
        self
    }

    /// Lets a tab be dragged; it gets its place and the one it is dropped on.
    pub fn on_move(mut self, f: impl Fn(usize, usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_move = Some(Rc::new(f));
        self
    }

    /// What can be done with a tab, on a right click.
    pub fn menu(mut self, make: impl Fn(usize, &mut App) -> Menu + 'static) -> Self {
        self.menu = Some(Rc::new(make));
        self
    }
}

/// The scroll of a strip of tabs, which brings each newly picked one into view.
pub fn follow(id: ElementId, picked: usize, window: &mut Window, cx: &mut App) -> ScrollHandle {
    let state = window.use_keyed_state((id, "follow"), cx, |_, _| (ScrollHandle::new(), None));
    state.update(cx, |(scroll, shown), _| {
        if *shown != Some(picked) {
            scroll.scroll_to_item(picked);
            // Before the first frame there is nothing to scroll.
            match scroll.children_count() {
                0 => window.request_animation_frame(),
                _ => *shown = Some(picked),
            }
        }
        scroll.clone()
    })
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (n, picked) = (self.tabs.len(), self.picked);
        // The strip's one focus, which the picked tab has.
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
        let focus = focus.read(cx).clone();
        let scroll = follow(self.id.clone(), picked, window, cx);
        let tabs: Vec<_> = (self.tabs.into_iter().enumerate())
            .map(|(ix, tab)| {
                let close = self
                    .on_close
                    .clone()
                    .map(|f| close(ix, &tab, ix == picked, f, cx));
                let (pick, again) = (self.on_pick.clone(), self.on_again.clone());
                let (id, title) = (tab.id.clone(), tab.title.clone());
                let face = face(tab, ix == picked, cx)
                    .when(self.fit, |b| b.flex_initial().min_w_0().overflow_hidden())
                    .aria_position_in_set(ix + 1)
                    .aria_size_of_set(n)
                    .focusable(ix == picked)
                    .when(ix == picked, |b| b.track_focus(&focus))
                    .when(close.is_none(), |b| b.pr(space::TAB))
                    .children(close)
                    .on_click(move |e: &ClickEvent, window, cx| match &again {
                        Some(again) if e.click_count() > 1 => again(ix, window, cx),
                        _ => pick(ix, window, cx),
                    });
                let face = match self.menu.clone() {
                    Some(make) => context_menu(id, face, move |cx| make(ix, cx))
                        .flex_none()
                        .into_any_element(),
                    None => face.into_any_element(),
                };
                let Some(moved) = self.on_move.clone() else {
                    return face;
                };
                let (strip, pick) = (self.id.clone(), self.on_pick.clone());
                let what = ((strip.clone(), ix), title);
                let drop = move |(of, from): &(ElementId, usize), w: &mut Window, cx: &mut App| {
                    if *of == strip {
                        moved(*from, ix, w, cx);
                    }
                };
                movable(("place", ix), Axis::Horizontal, ix, what, face, drop)
                    .flex_none()
                    // A click that slips becomes a drag and is never a click.
                    .on_mouse_down(MouseButton::Left, move |_, w, cx| pick(ix, w, cx))
                    .into_any_element()
            })
            .collect();
        let go = self.on_pick;
        let list = row()
            .id(self.id)
            .test_support()
            .role(Role::TabList)
            .w_full()
            .gap(space::XS / 2.)
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .children(tabs)
            .when_some(self.on_close, |d, close| {
                d.on_key_down(move |e: &KeyDownEvent, window, cx| {
                    if matches!(e.keystroke.key.as_str(), "delete" | "backspace") {
                        cx.stop_propagation();
                        close(picked, window, cx);
                    }
                })
            });
        // Nothing is picked when it is past the end.
        let at = picked.min(n.saturating_sub(1));
        walks(list, Axis::Horizontal, at, n, move |to, window, cx| {
            go(to, window, cx);
        })
    }
}

fn face(tab: Tab, picked: bool, cx: &App) -> Base {
    let c = colors(cx);
    let name = match tab.dirty {
        true => format!("{}, not saved", tab.title).into(),
        false => tab.title.clone(),
    };
    let title = small(tab.title.clone()).strong().whole();
    let title = match tab.file {
        true => title.elides_middle(),
        false => title,
    };
    Base::new(tab.id)
        .role(Role::Tab)
        .accessibility_label(name)
        .aria_selected(picked)
        .group("tab")
        .flex_none()
        .h(height::control())
        .pl(space::TAB)
        .pr(space::XS)
        .gap(space::ICON)
        .rounded_full()
        .cursor_pointer()
        .text_color(if picked { c.t1 } else { c.t2 })
        .when(picked, |b| b.bg(c.sel))
        // A picked tab watches the pointer too, or once left it still looks pointed at.
        .hover(|s| match picked {
            true => s,
            false => s.bg(c.hov).text_color(c.t1),
        })
        .focus_visible(|s| ring_inside(s, c))
        .when_some(tab.tip, |b, t| b.tooltip(tip(t)))
        .when(tab.passing, |b| b.italic())
        .child(target(None, Some(tab.title)))
        .child(div().min_w_0().max_w(width::tag()).child(title))
        .children(tab.count.map(|n| tiny(n.to_string()).faint()))
        .children(tab.waits.map(|why| dot(Tone::Waits, why)))
}

/// Closes the tab. Until the pointer comes, the mark of what is not saved is in its place.
fn close(ix: usize, tab: &Tab, picked: bool, act: OnTab, cx: &App) -> impl IntoElement + use<> {
    let shown = if picked && !tab.dirty { 1. } else { 0. };
    let dirty = tab.dirty.then(|| {
        (div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center())
        .group_hover("tab", |s| s.opacity(0.))
        .child(div().size(DOT).rounded_full().bg(colors(cx).t2))
    });
    let name = format!("Close {}", tab.title);
    let cross = cross(("close", ix), name, move |w, cx| act(ix, w, cx), cx)
        .opacity(shown)
        .group_hover("tab", |s| s.opacity(1.));
    div()
        .relative()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(dirty)
        .child(cross)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, px};

    use super::*;
    use crate::stage::{press, stage};

    type Open = Rc<RefCell<(Vec<usize>, usize)>>;

    /// Files 0, 1… of which the first is picked, in a strip 400 px wide.
    fn files(n: usize, cx: &mut TestAppContext) -> (VisualTestContext, Open) {
        let open: Open = Rc::new(RefCell::new(((0..n).collect(), 0)));
        let now = open.clone();
        let cx = stage(cx, move |_, _| {
            let (pick, close) = (now.clone(), now.clone());
            let (files, picked) = now.borrow().clone();
            let tabs = tabs(
                "files",
                files.iter().map(|n| tab(("file", *n), format!("{n}.rs"))),
            );
            let tabs = tabs
                .picked(picked)
                .on_pick(move |n, window, _| {
                    pick.borrow_mut().1 = n;
                    window.refresh();
                })
                .on_close(move |n, window, _| {
                    close.borrow_mut().0.remove(n);
                    window.refresh();
                });
            div().w(px(400.)).child(tabs)
        });
        (cx, open)
    }

    #[gpui_kit::test]
    fn arrows_pick_and_delete_closes(cx: &mut TestAppContext) {
        let (mut cx, open) = files(3, cx);
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["right", "delete"]);
        cx.update(|w, _| {
            assert_eq!(*open.borrow(), (vec![0, 2], 1));
            assert_eq!(w.find(("file", 2_usize)).focused(), Some(true));
        });
    }

    #[gpui_kit::test]
    fn the_cross_closes_and_does_not_pick(cx: &mut TestAppContext) {
        let (mut cx, open) = files(3, cx);
        cx.update(|w, cx| {
            w.hover(("file", 2_usize), cx);
            w.click(("close", 2_usize), cx);
        });
        assert_eq!(*open.borrow(), (vec![0, 1], 0));
    }

    #[gpui_kit::test]
    fn the_picked_one_of_many_comes_into_view(cx: &mut TestAppContext) {
        let (mut cx, _) = files(20, cx);
        cx.update(|w, cx| w.focus_next(cx));
        press(&mut cx, &["end"]);
        cx.update(|w, _| {
            let (last, strip) = (w.find(("file", 19_usize)), w.find("files"));
            assert!(last.bounds().right() <= strip.bounds().right());
            assert!(w.find(("file", 0_usize)).bounds().right() < strip.bounds().left());
        });
    }
}
