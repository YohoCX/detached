//! A small word on what it stands beside: a branch, a kind, a state.

use std::rc::Rc;

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::menu::{Make, Menu, under};
use super::tip::{tip, wider};
use crate::Tone;
use crate::basis::{focus_of, ring, target, tiny, unfocused};
use crate::theme::colors;
use crate::tokens::{height, space, text, width};

#[derive(IntoElement)]
pub struct Tag {
    word: SharedString,
    tone: Tone,
}

pub fn tag(word: impl Into<SharedString>) -> Tag {
    Tag {
        word: word.into(),
        tone: Tone::Dim,
    }
}

impl Tag {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let most = width::tag();
        let cut = wider(&self.word, text::tiny(), most - space::ROW * 2., window);
        let c = colors(cx);
        div()
            .id(self.word.clone())
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .h(height::tag())
            .max_w(most)
            .px(space::ROW)
            .rounded_full()
            .bg(match self.tone {
                Tone::Ink | Tone::Dim | Tone::Faint => c.at,
                tone => tone.color(cx).opacity(0.12),
            })
            .when(cut, |d| d.tooltip(tip(self.word.clone())))
            .child(tiny(self.word).tone(self.tone))
    }
}

/// A tag with a menu under it.
#[derive(IntoElement)]
pub struct TagMenu {
    id: ElementId,
    word: SharedString,
    aside: Option<SharedString>,
    tip: Option<SharedString>,
    make: Make,
}

/// The menu is made anew each time it opens.
pub fn tag_menu(
    id: impl Into<ElementId>,
    word: impl Into<SharedString>,
    make: impl Fn(&mut App) -> Menu + 'static,
) -> TagMenu {
    TagMenu {
        id: id.into(),
        word: word.into(),
        aside: None,
        tip: None,
        make: Rc::new(make),
    }
}

impl TagMenu {
    /// A fainter word after the first.
    pub fn aside(mut self, word: impl Into<SharedString>) -> Self {
        self.aside = Some(word.into());
        self
    }

    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
}

impl RenderOnce for TagMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, height::tag() / 2., window, cx);
        let name: SharedString = match &self.aside {
            Some(aside) => format!("{} {aside}", self.word).into(),
            None => self.word.clone(),
        };
        under(self.id.clone(), self.make, window, cx, |open, show, cx| {
            let c = colors(cx);
            unfocused(Base::new(self.id))
                .accessibility_label(name.clone())
                .aria_expanded(open)
                .track_focus(&focus)
                .flex_none()
                .h(height::tag())
                .max_w(width::tag())
                .px(space::ROW)
                .gap(space::XS)
                .rounded_full()
                .bg(if open { c.sel } else { c.at })
                .cursor_pointer()
                .hover(|s| s.bg(c.sel))
                .children(ring)
                .child(target(None, Some(name)))
                .child(div().flex_none().child(tiny(self.word).dim()))
                .children(self.aside.map(|word| tiny(word).faint()))
                .when_some(self.tip, |b, words| {
                    b.aria_description(words.clone()).tooltip(tip(words))
                })
                .on_click(show)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use crate::controls::{item, menu};
    use crate::stage::{settle, stage};

    #[gpui_kit::test]
    fn a_tag_reads_out_both_words_and_its_menu_acts(cx: &mut TestAppContext) {
        let done = Rc::new(Cell::new(false));
        let set = done.clone();
        let mut cx = stage(cx, move |_, _| {
            let set = set.clone();
            tag_menu("key", "DET-1", move |_| {
                let set = set.clone();
                menu().item(item("done", "Done").on_click(move |_, _| set.set(true)))
            })
            .aside("To Do")
        });
        let name = cx.update(|w, _| w.find("key").label().map(String::from));
        assert_eq!(name.as_deref(), Some("DET-1 To Do"));
        for id in ["key", "done"] {
            cx.update(|w, cx| w.click(id, cx));
            settle(&mut cx);
        }
        assert!(done.get());
    }
}
