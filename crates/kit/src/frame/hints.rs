//! What the keyboard can do now: letters over the controls, and the keys that go on from those
//! already pressed.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Deferred, FocusHandle, InteractiveElement, Keystroke, Modifiers, ParentElement,
    ScrollEvent, StatefulInteractiveElement, Styled, Window, canvas, deferred, div,
    prelude::FluentBuilder, px,
};

use crate::basis::{Found, column, long, panel, press, row, scroll, small, targets, tiny};
use crate::theme::{colors, theme};
use crate::tokens::{height, radius, space, text, window};

struct Label {
    code: String,
    target: Found,
}

fn code(n: usize) -> Option<String> {
    let letter = |i| char::from(b'a' + i as u8);
    (n < 26 * 26).then(|| format!("{}{}", letter(n % 26), letter(n / 26)))
}

/// Two letters over each control on screen; typed, they press it.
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

    pub fn open(&mut self, window: &Window, cx: &App) {
        self.first = None;
        self.labels = (targets(window, cx).into_iter())
            .zip((0..).map_while(code))
            .map(|(target, code)| Label { code, target })
            .collect();
        self.focus = window.focused(cx);
    }

    /// Whether there were any.
    pub fn clear(&mut self) -> bool {
        std::mem::take(self).is_open()
    }

    pub fn key(&mut self, key: &Keystroke, navigating: bool, window: &mut Window, cx: &mut App) {
        if !self.is_open() {
            return;
        }
        let here = navigating && window.focused(cx) == self.focus;
        if here && key.is_modifier_key() {
            return;
        }
        window.refresh();
        if !here || key.modifiers != Modifiers::none() {
            self.clear();
            return;
        }
        cx.stop_propagation();
        let mut chars = key.key.chars();
        if let (Some(letter @ 'a'..='z'), None) = (chars.next(), chars.next()) {
            let typed: String = self.first.into_iter().chain([letter]).collect();
            let found = self.labels.iter().find(|l| l.code.starts_with(&typed));
            match (self.first, found) {
                (None, Some(_)) => {
                    self.first = Some(letter);
                    return;
                }
                (Some(_), Some(label)) => {
                    let target = label.target.clone();
                    window.defer(cx, move |w, cx| press(&target, w, cx));
                }
                _ => {}
            }
        }
        self.clear();
    }

    pub fn render(
        &mut self,
        window: &Window,
        cx: &App,
        on_scroll: impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static,
    ) -> Option<Deferred> {
        if window.focused(cx) != self.focus {
            self.clear();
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
        let (c, all) = (colors(cx), window.viewport_size());
        let mut style = window.text_style();
        style.font_family = theme(cx).mono.clone();
        let badge_w = long("ww", text::code(), &style, window).ceil() + space::XS * 2.;
        let badge_h = height::letter();
        let shown = |l: &&Label| self.first.is_none_or(|first| l.code.starts_with(first));
        let labels = self.labels.iter().filter(shown).map(|label| {
            let at = label.target.at;
            let x = (at.x - space::LG).min(all.width - badge_w);
            let y = (at.y - space::SM).min(all.height - badge_h);
            row()
                .id(format!("key-hint.label.{}", label.code))
                .test_support()
                .aria_label(label.code.clone())
                .when_some(label.target.name.clone(), |d, name| {
                    d.aria_description(name)
                })
                .absolute()
                .left(x.max(px(0.)))
                .top(y.max(px(0.)))
                .h(badge_h)
                .px(space::XS)
                .rounded(radius::LETTER)
                .bg(c.pri)
                .text_color(c.onpri)
                .child(crate::basis::code(label.code.clone()))
        });
        let labels = div().absolute().inset_0().child(scroll).children(labels);
        Some(deferred(labels).with_priority(usize::MAX))
    }
}

/// Acts under one heading: the id, the keys and the name of each.
pub struct KeyGroup {
    pub title: &'static str,
    pub keys: Vec<(&'static str, String, &'static str)>,
}

/// The keys that go on from those pressed, a column a group.
pub fn next_keys(groups: Vec<KeyGroup>, cx: &App) -> Option<Deferred> {
    if groups.is_empty() {
        return None;
    }
    let line = |(id, keys, title): (&'static str, String, &'static str)| {
        row()
            .id(format!("key-hint.next.{id}"))
            .test_support()
            .aria_label(title)
            .aria_description(keys.clone())
            .gap(space::MD)
            .h(height::row())
            .child(div().flex_1().min_w_0().child(small(title)))
            .child(div().flex_none().child(tiny(keys).dim()))
    };
    let group = |group: KeyGroup| {
        column()
            .gap_0()
            .w(window::rail())
            .max_w_full()
            .min_w_0()
            .child(tiny(group.title).dim())
            .children(group.keys.into_iter().map(line))
    };
    let cols = row()
        .flex_wrap()
        .items_start()
        .min_w_0()
        .gap(space::XL)
        .px(space::XL)
        .py(space::LG)
        .children(groups.into_iter().map(group));
    let card = panel(cx)
        .id("key-hint.card")
        .test_support()
        .min_w_0()
        .max_w_full()
        .max_h_full()
        .child(scroll("key-hint.scroll", cols));
    let place = (row().id("key-hint.which").test_support())
        .absolute()
        .inset(space::XL)
        .items_end()
        .justify_center()
        .child(card);
    Some(deferred(place).with_priority(usize::MAX))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, OnceCell, RefCell};
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, Focusable, IntoElement, TestAppContext, size};

    use super::*;
    use crate::basis::target;
    use crate::controls::{AreaState, FieldState, button, field, item, menu, menu_button};
    use crate::patterns::{col, composer, list_row, table};
    use crate::stage::{settle, stage};
    use crate::theme::Theme;
    use crate::tokens::BODY;

    #[test]
    fn labels_are_unique_pairs() {
        let codes: std::collections::HashSet<_> = (0..).map_while(code).collect();
        assert_eq!(codes.len(), 26 * 26);
        assert!(codes.contains("aa") && codes.contains("zz"));
        assert!(codes.iter().all(|s| s.len() == 2));
    }

    #[gpui_kit::test]
    fn hints_and_next_keys_stay_inside_the_window(cx: &mut TestAppContext) {
        let labels = Rc::new(RefCell::new(Labels::default()));
        let show_next = Rc::new(Cell::new(false));
        let (l, next) = (labels.clone(), show_next.clone());
        let mut cx = stage(cx, move |w, cx| {
            let groups = next.get().then(|| {
                let col = |title, ids: &[&'static str]| KeyGroup {
                    title,
                    keys: ids
                        .iter()
                        .map(|id| (*id, "K".into(), "Open this action"))
                        .collect(),
                };
                vec![
                    col("Go to", &["g0", "g1", "g2", "g3", "g4", "g5", "g6"]),
                    col(
                        "Mission",
                        &["m0", "m1", "m2", "m3", "m4", "m5", "m6", "m7", "m8"],
                    ),
                    col("Tools", &["t0", "t1", "t2", "t3", "t4", "t5"]),
                    col("Window", &["w0", "w1", "w2"]),
                ]
            });
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(px(8.))
                        .child(target(None, Some("Corner".into()))),
                )
                .children(l.borrow_mut().render(w, cx, |_, _, _| ()))
                .children(groups.and_then(|g| next_keys(g, cx)))
        });
        cx.update(|_, cx| {
            Theme {
                text: BODY * 2.,
                ..Theme::default()
            }
            .install(cx);
        });
        cx.simulate_resize(size(px(800.), px(600.)));
        let (view, badge, card, item) = cx.update(|w, cx| {
            w.render_frame(cx);
            labels.borrow_mut().open(w, cx);
            w.render_frame(cx);
            let badge = w.find("key-hint.label.aa").bounds();
            labels.borrow_mut().clear();
            show_next.set(true);
            w.render_frame(cx);
            let card = w.find("key-hint.card").bounds();
            let item = w.find("key-hint.next.g0").bounds();
            let view = w.viewport_size();
            Theme::default().install(cx);
            (view, badge, card, item)
        });
        assert!(
            badge.left() >= px(0.)
                && badge.top() >= px(0.)
                && badge.right() <= view.width
                && badge.bottom() <= view.height,
            "hint badge clipped: {badge:?} in {view:?}"
        );
        assert!(
            card.left() >= px(0.)
                && card.top() >= px(0.)
                && card.right() <= view.width
                && card.bottom() <= view.height,
            "next_keys card overflowed: {card:?} in {view:?}"
        );
        assert!(item.size.width >= px(200.), "column crushed: {item:?}");
    }

    #[gpui_kit::test]
    fn hints_reach_fields_composer_tables_fold_arrows_and_menus(cx: &mut TestAppContext) {
        let input_cell = Rc::new(OnceCell::new());
        let locked_cell = Rc::new(OnceCell::new());
        let area_cell = Rc::new(OnceCell::new());
        let (input_out, area_out) = (input_cell.clone(), area_cell.clone());
        let sorted = Rc::new(Cell::new(0usize));
        let picked = Rc::new(Cell::new(0usize));
        let folded = Rc::new(Cell::new(false));
        let acted = Rc::new(Cell::new(false));
        let (sort, pick, fold, act) = (
            sorted.clone(),
            picked.clone(),
            folded.clone(),
            acted.clone(),
        );
        let mut cx = stage(cx, move |w, cx| {
            let input = input_cell.get_or_init(|| cx.new(|cx| FieldState::new(w, cx)));
            let locked = locked_cell.get_or_init(|| cx.new(|cx| FieldState::new(w, cx)));
            let area = area_cell.get_or_init(|| cx.new(|cx| AreaState::new(w, cx)));
            let (sort, pick, fold, act) = (sort.clone(), pick.clone(), fold.clone(), act.clone());
            column()
                .size_full()
                .gap(space::SM)
                .p(space::MD)
                .child(field("name", input, "Name"))
                .child(field("locked", locked, "Locked").disabled(true))
                .child(composer("compose", area, |_| div().into_any_element()))
                .child(
                    div().h(px(120.)).child(
                        table("rows", "Items", [col("Item")], 1, |_, _, _| {
                            vec![small("Row one").into_any_element()]
                        })
                        .on_sort(move |_, _, _| sort.set(sort.get() + 1))
                        .on_pick(move |_, _, _| pick.set(pick.get() + 1)),
                    ),
                )
                .child(
                    list_row("folder", "src")
                        .branch(0, Some(false))
                        .on_fold(move |open, _, _| fold.set(open)),
                )
                .child(menu_button(button("more", "More"), move |_| {
                    let act = act.clone();
                    menu()
                        .item(item("act", "Act").on_click(move |_, _| act.set(true)))
                        .item(item("off", "Off").disabled(true))
                }))
        });
        settle(&mut cx);
        let input = input_out.get().unwrap().clone();
        let area = area_out.get().unwrap().clone();
        let by_name = |name: &str, w: &Window, cx: &App| {
            targets(w, cx)
                .into_iter()
                .find(|t| t.name.as_deref() == Some(name))
        };

        cx.update(|w, cx| {
            assert!(by_name("Locked", w, cx).is_none());
            let hit = by_name("Name", w, cx).expect("field has no hint");
            press(&hit, w, cx);
            assert!(input.focus_handle(cx).is_focused(w));

            let hit = by_name("Message", w, cx).expect("composer has no hint");
            press(&hit, w, cx);
            assert!(area.focus_handle(cx).is_focused(w));

            let hit = by_name("Sort by Item", w, cx).expect("sort header has no hint");
            press(&hit, w, cx);
            assert_eq!(sorted.get(), 1);

            let row_bounds = w.find(("line", 0_usize)).bounds();
            let hit = targets(w, cx)
                .into_iter()
                .find(|t| row_bounds.contains(&t.at) && t.bounds.intersect(&row_bounds) == t.bounds)
                .expect("table row has no hint");
            press(&hit, w, cx);
            assert_eq!(picked.get(), 1);

            let hit = by_name("Expand", w, cx).expect("fold arrow has no hint");
            press(&hit, w, cx);
            assert!(folded.get());
        });

        cx.update(|w, cx| w.click("more", cx));
        settle(&mut cx);
        cx.update(|w, cx| {
            assert!(by_name("Off", w, cx).is_none());
            assert!(by_name("Name", w, cx).is_none());
            let hit = by_name("Act", w, cx).expect("menu item has no hint");
            press(&hit, w, cx);
            assert!(acted.get());
        });
    }
}
