//! What the keyboard can do now: letters over the controls, and the keys that go on from those
//! already pressed.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Deferred, FocusHandle, InteractiveElement, IntoElement, Keystroke, Modifiers,
    ParentElement, ScrollEvent, StatefulInteractiveElement, Styled, Window, canvas, deferred, div,
    prelude::FluentBuilder, px,
};

use crate::basis::{Found, column, panel, press, row, small, targets, tiny};
use crate::theme::colors;
use crate::tokens::{height, radius, space, width};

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
        let shown = |l: &&Label| self.first.is_none_or(|first| l.code.starts_with(first));
        let labels = self.labels.iter().filter(shown).map(|label| {
            let at = label.target.at;
            let x = (at.x - space::LG).min(all.width - space::XL);
            let y = (at.y - space::SM).min(all.height - space::XL);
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
                .h(height::letter())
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
            .w(width::menu())
            .min_w_0()
            .child(tiny(group.title).dim())
            .children(group.keys.into_iter().map(line))
    };
    let card = panel(cx)
        .id("key-hint.card")
        .test_support()
        .flex_row()
        .min_w_0()
        .gap(space::XL)
        .px(space::XL)
        .py(space::LG)
        .children(groups.into_iter().map(group));
    let place = (row().id("key-hint.which").test_support())
        .absolute()
        .bottom(space::XL)
        .left(space::XL)
        .right(space::XL)
        .justify_center()
        .child(card);
    Some(deferred(place).with_priority(usize::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_unique_pairs() {
        let codes: std::collections::HashSet<_> = (0..).map_while(code).collect();
        assert_eq!(codes.len(), 26 * 26);
        assert!(codes.contains("aa") && codes.contains("zz"));
        assert!(codes.iter().all(|s| s.len() == 2));
    }
}
