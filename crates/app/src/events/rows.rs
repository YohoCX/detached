//! Rows of the Events page, for the lists that stand on it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use kit::basis::{code, column, row};
use kit::colors;
use kit::controls::copy;
use kit::patterns::{ListRow, section};
use kit::tokens::{radius, space};

/// The whole of a row's text under it; `foot` is what can be done with it.
pub(crate) fn opened(
    name: &'static str,
    row_ix: usize,
    text: String,
    foot: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let c = colors(cx);
    let id = |part: &str| (SharedString::from(format!("{name}.{part}")), row_ix);
    let body = row()
        .w_full()
        .items_start()
        .gap(space::SM)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(code(text.clone()).wraps()),
        )
        .child(copy(id("copy"), "Copy", text.clone()));
    column()
        .id(id("detail"))
        .test_support()
        .role(Role::Group)
        .aria_label(text)
        .w_full()
        .gap(space::MD)
        .my(space::XS)
        .pl(space::CARD)
        .pr(space::SM)
        .py(space::MD)
        .rounded(radius::CARD)
        .bg(c.code)
        .text_color(c.t1)
        .child(body)
        .children(foot)
        .into_any_element()
}

/// The rows under a name, with `opened` after the row it belongs to.
pub(crate) fn rows_with(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    mut rows: Vec<ListRow>,
    opened: Option<(usize, AnyElement)>,
) -> AnyElement {
    let Some((at, opened)) = opened else {
        return section(id, name).rows(rows).into_any_element();
    };
    let after = rows.split_off(at + 1);
    column()
        .w_full()
        .gap_0()
        .child(section(id, name).rows(rows))
        .child(opened)
        .children(after)
        .into_any_element()
}
