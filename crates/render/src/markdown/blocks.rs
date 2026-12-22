//! The row with a block's Copy button.

use gpui_kit::{App, IntoElement, ParentElement, SharedString, Styled, div};
use ui::theme::{space, text, theme};

pub(super) fn code_actions(
    lang: Option<SharedString>,
    code: SharedString,
    cx: &App,
) -> impl IntoElement + use<> {
    actions(lang, "Copy the code", code, cx)
}

pub(super) fn table_actions(markdown: &str, cx: &App) -> impl IntoElement + use<> {
    actions(
        None,
        "Copy the table as Markdown",
        markdown.to_owned().into(),
        cx,
    )
}

/// A block's language and its Copy button.
fn actions(
    lang: Option<SharedString>,
    tip: &'static str,
    source: SharedString,
    cx: &App,
) -> impl IntoElement + use<> {
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(space::XS)
        .text_size(text::small())
        .text_color(theme(cx).muted)
        .children(lang.filter(|lang| !lang.is_empty()))
        .child(ui::copy_button("md.copy", tip, source).word("Copy"))
}
