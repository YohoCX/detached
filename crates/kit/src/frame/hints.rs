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
    use std::cell::{OnceCell, RefCell};
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, Bounds, Focusable, IntoElement, Point, TestAppContext, size};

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

    fn large(cx: &mut App) {
        let text = BODY * 2.;
        Theme {
            text,
            ..Theme::default()
        }
        .install(cx);
    }

    #[gpui_kit::test]
    fn letters_and_the_next_keys_stay_inside_the_window(cx: &mut TestAppContext) {
        let labels = Rc::new(RefCell::new(Labels::default()));
        let drawn = labels.clone();
        let mut cx = stage(cx, move |w, cx| {
            let key = |id| (id, "K".into(), "Open this action");
            let groups = [
                ["a", "b", "c", "d", "e", "f"],
                ["g", "h", "i", "j", "k", "l"],
            ];
            let groups = groups.map(|ids| KeyGroup {
                title: "Go to",
                keys: ids.map(key).into(),
            });
            let corner = div().absolute().right_0().bottom_0().size(px(8.));
            (div().relative().size_full())
                .child(corner.child(target(None, Some("Corner".into()))))
                .children(drawn.borrow_mut().render(w, cx, |_, _, _| ()))
                .children(next_keys(groups.into(), cx))
        });
        cx.update(|_, cx| large(cx));
        cx.simulate_resize(size(px(400.), px(300.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            labels.borrow_mut().open(w, cx);
            w.render_frame(cx);
            let all = Bounds::new(Point::default(), w.viewport_size());
            for id in ["key-hint.label.aa", "key-hint.card"] {
                let at = w.find(id).bounds();
                assert_eq!(all.union(&at), all, "{id} at {at:?}");
            }
            Theme::default().install(cx);
        });
    }

    #[gpui_kit::test]
    fn letters_reach_fields_tables_folds_and_menus(cx: &mut TestAppContext) {
        let done = Rc::new(RefCell::new(Vec::new()));
        let did = done.clone();
        let states = Rc::new(OnceCell::new());
        let made = states.clone();
        let mut cx = stage(cx, move |w, cx| {
            let (input, area) = made.get_or_init(|| {
                let input = cx.new(|cx| FieldState::new(w, cx));
                (input, cx.new(|cx| AreaState::new(w, cx)))
            });
            let does = |what: &'static str| {
                let did = did.clone();
                move || did.borrow_mut().push(what)
            };
            let (sort, pick, fold, act) = (does("sort"), does("pick"), does("fold"), does("act"));
            let row = |_, _: &mut Window, _: &mut App| vec![small("One").into_any_element()];
            let rows = table("rows", "Items", [col("Item")], 1, row)
                .on_sort(move |_, _, _| sort())
                .on_pick(move |_, _, _| pick());
            let folder = list_row("folder", "src").branch(0, Some(false));
            column()
                .size_full()
                .child(field("name", input, "Name"))
                .child(composer("compose", area, |_| div().into_any_element()))
                .child(div().h(px(120.)).child(rows))
                .child(folder.on_fold(move |_, _, _| fold()))
                .child(menu_button(button("more", "More"), move |_| {
                    let act = act.clone();
                    let off = item("off", "Off").disabled(true);
                    menu()
                        .item(item("act", "Act").on_click(move |_, _| act()))
                        .item(off)
                }))
        });
        settle(&mut cx);
        let hit = |name: &str, w: &mut Window, cx: &mut App| {
            let mut all = targets(w, cx).into_iter();
            let found = all.find(|t| t.name.as_deref() == Some(name));
            found.is_some_and(|t| {
                press(&t, w, cx);
                true
            })
        };
        cx.update(|w, cx| {
            let (input, area) = states.get().unwrap();
            assert!(hit("Name", w, cx) && input.focus_handle(cx).is_focused(w));
            assert!(hit("Message", w, cx) && area.focus_handle(cx).is_focused(w));
            assert!(hit("Sort by Item", w, cx) && hit("Expand", w, cx));
            let line = w.find(("line", 0_usize)).bounds();
            let line = targets(w, cx).into_iter().find(|t| line.contains(&t.at));
            press(&line.unwrap(), w, cx);
            w.click("more", cx);
        });
        settle(&mut cx);
        cx.update(|w, cx| assert!(!hit("Off", w, cx) && !hit("Name", w, cx) && hit("Act", w, cx)));
        assert_eq!(*done.borrow(), ["sort", "fold", "pick", "act"]);
    }
}
