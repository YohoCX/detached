//! A piece of code in a text: a head with its file, what changed and Copy, and the code under it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Div, ElementId, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled, StyledText,
    Window, div,
};

use crate::basis::{Icon, column, row, tiny};
use crate::controls::{copy, counts};
use crate::highlight::{Colors, Language, Styles, Syntax};
use crate::theme::{colors, theme};
use crate::tokens::{ICON_SMALL, height, radius, space, text as size};

#[derive(IntoElement)]
pub struct Card {
    id: ElementId,
    name: SharedString,
    counts: Option<(usize, usize)>,
    copy: Option<SharedString>,
    body: Vec<AnyElement>,
}

/// `name` is a file, or a language. Its button that copies is `copy`.
pub fn card(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Card {
    Card {
        id: id.into(),
        name: name.into(),
        counts: None,
        copy: None,
        body: Vec::new(),
    }
}

impl Card {
    /// Lines added and removed.
    pub fn counts(mut self, added: usize, removed: usize) -> Self {
        self.counts = Some((added, removed));
        self
    }

    /// What its button copies.
    pub fn copy(mut self, text: impl Into<SharedString>) -> Self {
        self.copy = Some(text.into());
        self
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let head = row()
            .h(height::code_head())
            .pl(space::INPUT)
            .pr(space::XS)
            .child(
                div()
                    .flex_none()
                    .text_color(c.t3)
                    .child(Icon::File.size(ICON_SMALL)),
            )
            .child(tiny(self.name).dim())
            .children(self.counts.map(|(added, removed)| counts(added, removed)))
            .child(div().flex_1())
            .children(self.copy.map(|text| copy("copy", "Copy the code", text)));
        column()
            .id(self.id)
            .test_support()
            .w_full()
            .gap_0()
            .rounded(radius::CARD)
            .bg(c.code)
            .child(head)
            .children(self.body)
    }
}

/// What was colored, for which text and in which colors.
struct Painted {
    text: SharedString,
    colors: Colors,
    styles: Styles,
}

/// All of a short `text` in the colors of its language; long lines scroll.
#[derive(IntoElement)]
pub struct Lines {
    id: ElementId,
    language: &'static Language,
    text: SharedString,
}

pub fn lines(
    id: impl Into<ElementId>,
    language: &'static Language,
    text: impl Into<SharedString>,
) -> Lines {
    Lines {
        id: id.into(),
        language,
        text: text.into(),
    }
}

impl RenderOnce for Lines {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let painted = window.use_keyed_state((self.id.clone(), "painted"), cx, |_, _| None);
        let of = Colors::of(colors(cx));
        let styles: Styles = painted.update(cx, |painted: &mut Option<Painted>, _| {
            let fresh = |p: &&mut Painted| p.text == self.text && p.colors == of;
            if let Some(p) = painted.as_mut().filter(fresh) {
                return p.styles.clone();
            }
            // What takes longer than a frame stays plain.
            let syntax = Syntax::at_once(self.language, &self.text);
            let styles = syntax.map_or(Styles::new(), |s| s.styles(0..self.text.len(), &of));
            *painted = Some(Painted {
                text: self.text.clone(),
                colors: of,
                styles: styles.clone(),
            });
            styles
        });
        let plain = |s: &HighlightStyle| *s == HighlightStyle::default();
        let styles = styles.into_iter().filter(|(_, s)| !plain(s));
        body(cx)
            .id(self.id)
            .overflow_x_scroll()
            .child(StyledText::new(self.text.trim_end().to_string()).with_highlights(styles))
    }
}

/// The place under a card's head, in the letters of code.
fn body(cx: &App) -> Div {
    div()
        .w_full()
        .px(space::CARD)
        .pt(space::XS / 2.)
        .pb(space::INPUT)
        .whitespace_nowrap()
        .font_family(theme(cx).mono.clone())
        .text_size(size::code())
        .line_height(height::line())
        .text_color(colors(cx).t1)
}
