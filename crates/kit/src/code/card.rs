//! A piece of code in a text: a head with its file, what changed and Copy, and the code under it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, HighlightStyle, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    StyledText, Task, Window, div,
};

use crate::basis::{Icon, column, edged, row, tiny};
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
    inset: bool,
    body: Vec<AnyElement>,
}

/// `name` is a file, or a language. Its button that copies is `copy`.
pub fn card(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Card {
    Card {
        id: id.into(),
        name: name.into(),
        counts: None,
        copy: None,
        inset: false,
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

    /// Only an edge around it, for one that lies on a card and takes its ground.
    pub fn inset(mut self) -> Self {
        self.inset = true;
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
        let ground = match self.inset {
            true => edged(column(), c.line),
            false => column().bg(c.code),
        };
        ground
            .id(self.id)
            .test_support()
            .w_full()
            .gap_0()
            .rounded(radius::CARD)
            .child(head)
            .children(self.body)
    }
}

/// The colors of a text, once they are ready.
struct Painted {
    text: SharedString,
    colors: Colors,
    styles: Styles,
    _late: Task<()>,
}

impl Painted {
    fn new(
        language: &'static Language,
        text: SharedString,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> Self {
        let styles = move |syntax: Syntax, text: &str| {
            let plain = |s: &HighlightStyle| *s == HighlightStyle::default();
            let styles = syntax.styles(0..text.len(), &colors).into_iter();
            styles.filter(|(_, s)| !plain(s)).collect::<Styles>()
        };
        let at_once = Syntax::at_once(language, &text).map(|s| styles(s, &text));
        let late = match at_once {
            Some(_) => Task::ready(()),
            None => {
                let text = text.clone();
                let styles =
                    cx.background_spawn(async move { styles(Syntax::of(language, &text), &text) });
                cx.spawn(async move |painted, cx| {
                    let styles = styles.await;
                    let _ = painted.update(cx, |painted, cx| {
                        painted.styles = styles;
                        cx.notify();
                    });
                })
            }
        };
        Self {
            text,
            colors,
            styles: at_once.unwrap_or_default(),
            _late: late,
        }
    }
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
        let (language, of) = (self.language, Colors::of(colors(cx)));
        let text: SharedString = self.text.trim_end().to_string().into();
        let painted = window.use_keyed_state((self.id.clone(), "painted"), cx, |_, cx| {
            Painted::new(language, text.clone(), of, cx)
        });
        painted.update(cx, |painted, cx| {
            if painted.text != text || painted.colors != of {
                *painted = Painted::new(language, text.clone(), of, cx);
            }
        });
        let styles = painted.read(cx).styles.clone();
        body(cx)
            .id(self.id)
            .overflow_x_scroll()
            .child(StyledText::new(text).with_highlights(styles))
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
        .text_color(colors(cx).plain())
}
