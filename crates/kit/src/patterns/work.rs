//! What an agent did between its words, as one line that opens to its steps.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, ring_inside, small, spinner, target, unfocused};
use crate::theme::colors;
use crate::tokens::{CHEVRON, height, radius, space};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Work {
    id: ElementId,
    words: SharedString,
    note: SharedString,
    open: bool,
    runs: bool,
    on_click: Option<Click>,
}

/// "Worked for 2m 14s", then "12 files, 3 commands".
pub fn work(
    id: impl Into<ElementId>,
    words: impl Into<SharedString>,
    note: impl Into<SharedString>,
) -> Work {
    Work {
        id: id.into(),
        words: words.into(),
        note: note.into(),
        open: false,
        runs: false,
        on_click: None,
    }
}

impl Work {
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// It goes on: a ring turns in the place of the chevron.
    pub fn runs(mut self, runs: bool) -> Self {
        self.runs = runs;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Work {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let mark = match (self.runs, self.open) {
            (true, _) => spinner(c.run).into_any_element(),
            (false, true) => Icon::Down.size(CHEVRON).into_any_element(),
            (false, false) => Icon::Chevron.size(CHEVRON).into_any_element(),
        };
        let mark = (div().flex().flex_none().items_center().justify_center())
            .size(CHEVRON)
            .text_color(c.t3)
            .child(mark);
        unfocused(Base::new(self.id))
            .accessibility_label(match self.note.is_empty() {
                true => self.words.clone(),
                false => format!("{}, {}", self.words, self.note).into(),
            })
            .aria_expanded(self.open)
            .max_w_full()
            .justify_start()
            .h(height::prose())
            // The chevron has air of its own around it.
            .ml(-space::XS / 2.)
            .gap(space::SM)
            .rounded(radius::ROW)
            .cursor_pointer()
            .text_color(c.t2)
            .hover(|s| s.text_color(c.t1))
            .focus_visible(|s| ring_inside(s, c))
            .child(target(None, Some(self.words.clone())))
            .child(mark)
            .child(div().flex_none().child(small(self.words)))
            .child(small(self.note).faint())
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
