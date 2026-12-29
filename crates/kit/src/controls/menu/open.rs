//! An open menu: its levels, the keys that walk in it and where it stands.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight, SelectUp};
use gpui_kit::base::{
    Align, FocusTrapElement, POPUP_PRIORITY, Placement, Positioner, TestSupportExt,
};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, AvailableSpace, Bounds, Context, Element, ElementId,
    Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Point, Role, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window,
    anchored, canvas, deferred, div, point, prelude::FluentBuilder, px, size,
};

use super::rows::reveal;
use super::{Make, Menu};
use crate::basis::{KEYS, brought, divider, hold, panel, target};
use crate::controls::{FieldEvent, FieldState, cross, search};
use crate::theme::{theme, within};
use crate::tokens::{MENU, height, radius, space, width};

/// Where a line of a list was last drawn, kept by the list from one drawing to the next.
pub type Spot = Rc<Cell<Bounds<Pixels>>>;

#[derive(Clone)]
pub(in crate::controls) enum Place {
    Under,
    UnderLine(Spot),
    Beside,
    At(Point<Pixels>),
}

/// The menu that was opened, or one opened from its items.
struct Level {
    menu: Rc<Menu>,
    shown: Vec<usize>,
    lit: Option<usize>,
    scroll: ScrollHandle,
    find: Option<(Entity<FieldState>, Subscription)>,
    /// Where it was drawn last.
    drawn: Spot,
}

impl Level {
    fn new(menu: Rc<Menu>, depth: usize, window: &mut Window, cx: &mut Context<Opener>) -> Self {
        let find = menu.is_long().then(|| {
            let find = cx.new(|cx| FieldState::new(window, cx).placeholder("Find"));
            let typed = cx.subscribe(&find, move |s, find, e: &FieldEvent, cx| {
                if matches!(e, FieldEvent::Change) {
                    s.search(depth, &find.read(cx).value(), cx);
                }
            });
            (find, typed)
        });
        Self {
            shown: menu.found(""),
            menu,
            lit: None,
            scroll: ScrollHandle::new(),
            find,
            drawn: Rc::default(),
        }
    }

    fn walk(&mut self, from: Option<usize>, back: bool) {
        self.lit = self.menu.next(&self.shown, from, back);
        reveal(&self.scroll, &self.shown, self.lit);
    }

    /// The menu inside the lit item.
    fn inside(&self) -> Option<Rc<Menu>> {
        self.menu.at(self.lit?)?.inside.clone()
    }
}

struct Open {
    levels: Vec<Level>,
    place: Place,
    focus: Option<FocusHandle>,
}

impl Open {
    fn focus_last(&self, window: &mut Window, cx: &mut App) {
        if let Some((find, _)) = self.levels.last().and_then(|l| l.find.as_ref()) {
            find.update(cx, |f, cx| f.focus(window, cx));
        } else if let Some(focus) = &self.focus {
            focus.focus(window, cx);
        }
    }
}

#[derive(Default)]
pub(super) struct Opener(Option<Open>);

impl Opener {
    pub fn of(id: ElementId, window: &mut Window, cx: &mut App) -> Entity<Self> {
        window.use_keyed_state((id, "menu"), cx, |_, _| Self::default())
    }

    /// How many menus are open, one from another.
    pub fn depth(&self) -> usize {
        self.0.as_ref().map_or(0, |o| o.levels.len())
    }

    /// Opened by a key, its first item is lit. An empty one does not open.
    pub fn show(&mut self, menu: Menu, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if menu.rows.is_empty() {
            return;
        }
        let mut level = Level::new(Rc::new(menu), 0, window, cx);
        if window.last_input_was_keyboard() {
            level.walk(None, false);
        }
        self.0 = Some(Open {
            levels: vec![level],
            place,
            focus: None,
        });
        cx.notify();
    }

    /// Makes the open menu anew: what its rows offer goes with the app, the rows stay in place.
    pub fn renew(this: &Entity<Self>, make: &Make, cx: &mut App) {
        if this.read(cx).depth() == 0 {
            return;
        }
        let mut now = Some(Rc::new(make(cx)));
        this.update(cx, |s, _| {
            for level in s.0.iter_mut().flat_map(|o| &mut o.levels) {
                let Some(made) = now else { break };
                level.menu = Rc::new(level.menu.renewed(&made));
                now = level.inside();
            }
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.0 = None;
        cx.notify();
    }

    fn search(&mut self, depth: usize, typed: &str, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.0
            && depth < open.levels.len()
        {
            open.levels.truncate(depth + 1);
            let level = &mut open.levels[depth];
            level.shown = level.menu.found(typed);
            level.walk(None, false);
            cx.notify();
        }
    }

    /// In the last level, where the keyboard is: from its lit row, or from an end.
    fn walk(&mut self, ends: bool, back: bool, cx: &mut Context<Self>) {
        if let Some(level) = self.0.as_mut().and_then(|o| o.levels.last_mut()) {
            level.walk(level.lit.filter(|_| !ends), back);
            cx.notify();
        }
    }

    /// Lights what is under the pointer and opens what is inside it.
    fn point(&mut self, depth: usize, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let deeper = self.depth() > depth + 1;
        let Some(open) = &mut self.0 else { return };
        let Some(level) = open.levels.get_mut(depth) else {
            return;
        };
        let lit = level.menu.at(n).filter(|i| !i.disabled).map(|_| n);
        let moved = level.lit != lit;
        level.lit = lit;
        let inside = level.inside();
        if moved || inside.is_some() != deeper {
            let had_find = open.levels[depth + 1..].iter().any(|l| l.find.is_some());
            open.levels.truncate(depth + 1);
            if let Some(inside) = inside {
                let next = Level::new(inside, depth + 1, window, cx);
                let focus_next = next.find.is_some();
                open.levels.push(next);
                if focus_next || had_find {
                    open.focus_last(window, cx);
                }
            } else if had_find {
                open.focus_last(window, cx);
            }
            cx.notify();
        }
    }

    /// Goes into the lit item's menu, if it has one.
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.0 else {
            return false;
        };
        let Some(inside) = open.levels.last().and_then(Level::inside) else {
            return false;
        };
        let depth = open.levels.len();
        let mut level = Level::new(inside, depth, window, cx);
        let focus_next = level.find.is_some();
        level.walk(None, false);
        open.levels.push(level);
        if focus_next {
            open.focus_last(window, cx);
        }
        cx.notify();
        true
    }

    /// Comes out of the last level, but not of the first.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.0.as_mut().filter(|o| o.levels.len() > 1) else {
            return false;
        };
        let had_find = open.levels.pop().is_some_and(|l| l.find.is_some());
        if had_find {
            open.focus_last(window, cx);
        }
        cx.notify();
        true
    }

    /// Does what the lit item is for.
    fn press(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        if this.update(cx, |s, cx| s.enter(window, cx)) {
            return;
        }
        let last = (this.read(cx).0.as_ref()).and_then(|o| o.levels.last());
        let Some((menu, lit)) = last.and_then(|l| Some((l.menu.clone(), l.lit?))) else {
            return;
        };
        this.update(cx, |s, cx| s.close(cx));
        if let Some(item) = menu.at(lit) {
            item.press(window, cx);
        }
    }

    /// The open menu, to stand in what it opens at.
    pub fn drawn(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let open = this.read(cx).0.as_ref()?;
        let place = open.place.clone();
        let first = open
            .levels
            .first()
            .and_then(|l| l.find.as_ref())
            .map(|(f, _)| f.focus_handle(cx));
        let focus = hold("menu", first, window, cx);
        this.update(cx, |s, _| {
            if let Some(open) = &mut s.0 {
                open.focus = Some(focus.clone());
            }
        });
        let out = this.clone();
        let list = level(this, 0, window, cx);
        let list = keyed(list, this).focus_trap(("menu", 0_usize), &focus);
        let list = within(theme(cx).colors.panel(), list);
        let list = afloat(place, list.into_any_element());
        let behind = behind(window, move |cx| out.update(cx, |s, cx| s.close(cx)));
        // Over a text of code it would take the font of code.
        let both = (div().absolute().inset_0()).font_family(theme(cx).font.clone());
        Some(both.child(behind).child(list).into_any_element())
    }
}

/// Under what floats: takes every press beside it, and calls `out`.
pub(in crate::controls) fn behind(
    window: &Window,
    out: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let whole = div()
        .w(window.viewport_size().width)
        .h(window.viewport_size().height)
        .occlude()
        .on_any_mouse_down(move |_, _, cx| out(cx));
    let whole = anchored().position(point(px(0.), px(0.))).child(whole);
    deferred(whole).with_priority(POPUP_PRIORITY - 1)
}

/// `list`, where Up and Down call `walk`, with whether it is back, also from a field in it.
pub(crate) fn finds<E: InteractiveElement>(list: E, walk: impl Fn(bool, &mut App) + 'static) -> E {
    let walk = Rc::new(walk);
    let down = walk.clone();
    list.key_context(KEYS)
        .on_action(move |_: &SelectUp, _, cx| walk(true, cx))
        .on_action(move |_: &SelectDown, _, cx| down(false, cx))
}

fn keyed<E: InteractiveElement>(list: E, this: &Entity<Opener>) -> E {
    let [walk, right, left, enter, escape, ends] = std::array::from_fn(|_| this.clone());
    finds(list, move |back, cx| {
        walk.update(cx, |s, cx| s.walk(false, back, cx))
    })
    .on_action(move |_: &SelectRight, window, cx| {
        right.update(cx, |s, cx| s.enter(window, cx));
    })
    .on_action(move |_: &SelectLeft, window, cx| {
        left.update(cx, |s, cx| s.leave(window, cx));
    })
    .on_action(move |_: &Confirm, window, cx| Opener::press(&enter, window, cx))
    .on_action(move |_: &Cancel, window, cx| {
        escape.update(cx, |s, cx| {
            if !s.leave(window, cx) {
                s.close(cx);
            }
        });
    })
    .on_key_down(move |e: &KeyDownEvent, _, cx| {
        let back = match e.keystroke.key.as_str() {
            "home" => false,
            "end" => true,
            _ => return,
        };
        cx.stop_propagation();
        ends.update(cx, |s, cx| s.walk(true, back, cx));
    })
}

/// `content` over everything and wholly in the window, beside what this fills.
pub(in crate::controls) fn afloat(place: Place, content: AnyElement) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let side = |of, placement| {
                Positioner::side(of)
                    .placement(placement)
                    .align(Align::Start)
                    .offset(space::XS)
            };
            let place = match place {
                Place::Under => side(bounds, Placement::Bottom),
                Place::UnderLine(spot) => side(spot.get(), Placement::Bottom),
                Place::Beside => side(bounds, Placement::Right),
                Place::At(at) => Positioner::corner(Anchor::TopLeft, at),
            };
            let mut place = (place.margin(space::SM).occlude())
                .child(content)
                .into_any_element();
            let room = AvailableSpace::MaxContent;
            place.layout_as_root(size(room, room), window, cx);
            // `Positioner` takes a list drawn at a negative offset for a taller one.
            window.defer_draw(place, Point::default(), POPUP_PRIORITY, None);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn level(
    this: &Entity<Opener>,
    depth: usize,
    window: &mut Window,
    cx: &mut App,
) -> impl Element + InteractiveElement + ParentElement + Styled + use<> {
    let deeper = this.read(cx).depth() > depth + 1;
    let mut inside = deeper.then(|| {
        let inside = level(this, depth + 1, window, cx).into_any_element();
        afloat(Place::Beside, inside).into_any_element()
    });
    let wide = (window.viewport_size().width - space::SM * 2.).min(width::menu_most());
    let most = (window.viewport_size().height - space::SM * 2.).min(height::menu());
    let open = this.read(cx).0.as_ref();
    let find = open
        .and_then(|o| o.levels.get(depth))
        .and_then(|l| l.find.as_ref())
        .map(|(f, _)| {
            let id = if depth == 0 {
                ElementId::from("find")
            } else {
                ElementId::from(("find", depth))
            };
            div()
                .flex_none()
                .px(MENU + space::SM)
                .child(search(id, f, "Find", cx).bare())
        });
    let searchable = find.is_some();
    let in_sight = open.and_then(|o| o.levels.get(depth));
    let in_sight = in_sight.map(|l| brought(l.drawn.clone()));
    let rows = open.and_then(|o| o.levels.get(depth)).map(|l| {
        l.menu
            .drawn(&l.shown, l.lit, &l.scroll, cx, |n, item, line| {
                let (point, press) = (this.clone(), this.clone());
                let lit = l.lit == Some(n);
                line.when(item.inside.is_some(), |b| b.aria_expanded(lit && deeper))
                    .when(!item.disabled, |b| {
                        b.child(target(None, Some(item.label.clone())))
                    })
                    .on_mouse_move(move |_, window, cx| {
                        point.update(cx, |s, cx| s.point(depth, n, window, cx))
                    })
                    .on_click(move |_, window, cx| {
                        let opens = press.update(cx, |s, cx| {
                            s.point(depth, n, window, cx);
                            if let Some(open) = &s.0
                                && open.levels.len() > depth + 1
                            {
                                open.focus_last(window, cx);
                                return true;
                            }
                            false
                        });
                        if !opens {
                            Opener::press(&press, window, cx);
                        }
                    })
                    .children(item.on_close.clone().map(|close| {
                        let menu = this.clone();
                        let act = move |window: &mut Window, cx: &mut App| {
                            menu.update(cx, |s, cx| s.close(cx));
                            close(window, cx);
                        };
                        cross(("close", n), format!("Close {}", item.label), act, cx)
                    }))
                    .children(lit.then(|| inside.take()).flatten())
            })
    });
    panel(cx)
        .rounded(radius::MENU)
        .id(("menu", depth))
        .test_support()
        .role(Role::Menu)
        .when(searchable, |d| d.min_w(width::tag()))
        .max_w(wide)
        .max_h(most)
        .when_some(find, |d, find| d.child(find).child(divider(cx)))
        .children(rows)
        .children(in_sight)
}
