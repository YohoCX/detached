//! The rows of a menu: which are shown, which one is lit and how they look. The palette's are the
//! same.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    AnyElement, App, Div, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::{Item, Menu, Row};
use crate::Tone;
use crate::basis::{Icon, Scroll, column, divider, panel, scroll, small, tiny};
use crate::controls::keys::chord;
use crate::fuzzy;
use crate::theme::colors;
use crate::tokens::{CHEVRON, ICON, ICON_SMALL, MENU, height, radius, space, width};

/// More items than this are found by typing.
const LONG: usize = 12;

/// How much is left of the words of an item that is off.
const OFF: f32 = 0.45;

impl Menu {
    pub(super) fn is_long(&self) -> bool {
        let items = (0..self.rows.len()).filter_map(|n| self.at(n));
        items.count() > self.search_over.unwrap_or(LONG)
    }

    /// The same rows in their places, each as it is in `now` if it is still there.
    pub(super) fn renewed(&self, now: &Menu) -> Menu {
        let same = |old: &Row| match old {
            Row::Item(old) => (now.rows.iter())
                .find(|new| matches!(new, Row::Item(new) if new.id == old.id))
                .cloned(),
            _ => None,
        };
        let rows = self.rows.iter();
        Menu {
            rows: rows.map(|r| same(r).unwrap_or_else(|| r.clone())).collect(),
            search_over: self.search_over,
        }
    }

    pub(crate) fn at(&self, n: usize) -> Option<&Item> {
        match self.rows.get(n) {
            Some(Row::Item(item)) => Some(item),
            _ => None,
        }
    }

    /// The rows to show: all, or the items `typed` is in with the names of their groups. An item is
    /// found by its group too: `shop/api`.
    pub(super) fn found(&self, typed: &str) -> Vec<usize> {
        if typed.trim().is_empty() {
            return (0..self.rows.len()).collect();
        }
        let (mut shown, mut group) = (vec![], None);
        for (n, row) in self.rows.iter().enumerate() {
            match row {
                Row::Group(name) => group = Some((n, name)),
                Row::Line => {}
                Row::Item(i) => {
                    let full = group.map(|(_, name)| format!("{name}/{}", i.label));
                    let mut texts = vec![full.as_deref().unwrap_or(&i.label)];
                    texts.extend([&i.about, &i.place].into_iter().flatten().map(|s| &**s));
                    if fuzzy::among(typed, &texts) {
                        let head = group.map(|(at, _)| at);
                        shown.extend(head.filter(|at| shown.iter().all(|s| s < at)));
                        shown.push(n);
                    }
                }
            }
        }
        shown
    }

    /// The next of the `shown` that can be pressed, around the end; the first or the last from
    /// nowhere.
    pub(crate) fn next(&self, shown: &[usize], lit: Option<usize>, back: bool) -> Option<usize> {
        let ways: Vec<_> = (shown.iter().copied())
            .filter(|n| self.at(*n).is_some_and(|i| !i.disabled))
            .collect();
        let n = ways.len();
        let to = match ways.iter().position(|w| Some(*w) == lit) {
            Some(at) => (at + if back { n - 1 } else { 1 }) % n,
            None if back => n.checked_sub(1)?,
            None => 0,
        };
        ways.get(to).copied()
    }

    /// The `shown` rows, `lit` lit. `act` gives an item what it does.
    pub(crate) fn drawn(
        &self,
        shown: &[usize],
        lit: Option<usize>,
        handle: &ScrollHandle,
        cx: &App,
        mut act: impl FnMut(usize, &Item, Base) -> Base,
    ) -> Scroll {
        let edge = || div().h(MENU);
        let any = |has: fn(&Item) -> bool| shown.iter().any(|n| self.at(*n).is_some_and(has));
        let (checks, icons) = (any(|i| i.checked.is_some()), any(|i| i.icon.is_some()));
        let mut group = None;
        let rows = shown
            .iter()
            .enumerate()
            .map(|(at, n)| match &self.rows[*n] {
                Row::Group(name) => {
                    group = Some(name.clone());
                    let needs_line = at > 0 && !matches!(self.rows[shown[at - 1]], Row::Line);
                    column()
                        .gap_0()
                        .children(
                            needs_line.then(|| div().px(MENU).py(space::XS).child(divider(cx))),
                        )
                        .child(
                            div()
                                .px(MENU + space::SM)
                                .pt(space::XS)
                                .pb(space::XS)
                                .child(tiny(name.clone()).dim()),
                        )
                        .into_any_element()
                }
                Row::Line => {
                    group = None;
                    (div().px(MENU).py(space::XS))
                        .child(divider(cx))
                        .into_any_element()
                }
                Row::Item(item) => {
                    let more = [&item.why, &item.about, &item.place, &group];
                    let more = more.into_iter().flatten().next().cloned();
                    let line = line(item, checks, icons, lit == Some(*n), cx);
                    let line = act(*n, item, line.when_some(more, Base::aria_description));
                    div().px(MENU).child(line).into_any_element()
                }
            });
        let rows: Vec<AnyElement> = rows.collect();
        let none = rows.is_empty().then(|| {
            div()
                .px(MENU + space::SM)
                .py(space::SM)
                .child(small("Nothing found").dim())
        });
        scroll("rows", edge())
            .track(handle)
            .children(rows)
            .children(none)
            .child(edge())
    }
}

impl Menu {
    /// The open menu without what opened it.
    pub(crate) fn face(self, lit: usize, cx: &App) -> Div {
        let rows = self.drawn(
            &self.found(""),
            Some(lit),
            &ScrollHandle::new(),
            cx,
            |_, _, l| l,
        );
        panel(cx)
            .rounded(radius::MENU)
            .max_w(width::menu_most())
            .child(rows)
    }
}

/// Brings the row lit among the `shown` into view.
pub(crate) fn reveal(handle: &ScrollHandle, shown: &[usize], lit: Option<usize>) {
    if let Some(at) = shown.iter().position(|n| Some(*n) == lit) {
        // Before the rows is the edge.
        handle.scroll_to_item(at + 1);
    }
}

impl Item {
    pub(crate) fn press(&self, window: &mut Window, cx: &mut App) {
        if let Some(act) = &self.on_click {
            act(window, cx);
        }
    }
}

/// What stands after the label gives way first, down to its dots.
fn after(id: &'static str, words: SharedString) -> impl IntoElement {
    let words = tiny(words).dim().whole();
    let after = div().id(id).min_w(ICON_SMALL).flex_shrink(1e6);
    after.child(words)
}

/// With room for a check and for an icon when other items have one.
fn line(item: &Item, checks: bool, icons: bool, lit: bool, cx: &App) -> Base {
    let c = colors(cx).panel();
    let tone = if item.danger { Tone::Bad } else { Tone::Ink };
    let keys = (item.keys.as_ref()).map(|k| SharedString::from(chord(k, cx)));
    let slot = |icon: Option<Icon>| div().flex_none().size(ICON).children(icon);
    let checked = (item.checked == Some(true)).then_some(Icon::Check);
    let words = div()
        .flex()
        .flex_1()
        .items_baseline()
        .min_w_0()
        .overflow_hidden()
        .gap(space::SM)
        .child(div().min_w_0().child(small(item.label.clone()).whole()))
        .children(item.about.clone().map(|a| after("about", a)))
        .children(item.place.clone().map(|p| after("place", p)));
    let words = match item.why.clone() {
        Some(why) => div()
            .flex_1()
            .min_w_0()
            .child(words.opacity(OFF))
            .child(tiny(why).dim()),
        None => words,
    };
    Base::new(item.id.clone())
        .role(match item.checked {
            Some(_) => Role::MenuItemCheckBox,
            None => Role::MenuItem,
        })
        .accessibility_label(item.label.clone())
        .disabled(item.disabled)
        .focusable(false)
        .relative()
        .w_full()
        .justify_start()
        .map(|b| match item.why {
            Some(_) => b.py(space::XS),
            None => b.h(height::menu_row()),
        })
        .px(space::SM)
        .gap(space::ROW)
        .rounded(radius::MENU_ROW)
        .text_color(tone.color(cx))
        .when_some(item.checked, |b, on| b.aria_toggled(on.into()))
        .when_some(keys.clone(), |b, k| b.aria_keyshortcuts(k))
        .when(item.disabled && item.why.is_none(), |b| b.opacity(OFF))
        .when(!item.disabled, |b| b.cursor_pointer())
        .when(lit, |b| b.bg(c.sel).aria_active_descendant())
        .children(checks.then(|| slot(checked)))
        .children(icons.then(|| slot(item.icon)))
        .when(item.indent, |b| b.child(div().flex_none().w(space::MD)))
        .child(words)
        .children(keys.map(|k| div().flex_none().child(tiny(k).dim())))
        .children(item.inside.is_some().then(|| Icon::Chevron.size(CHEVRON)))
}
