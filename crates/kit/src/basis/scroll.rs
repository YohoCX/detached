//! What is longer than its place: a scrolling part of a page, and a list that draws only the rows
//! in view.

use gpui_kit::base::{Scrollbar, ScrollbarHandle, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Bounds, Div, ElementId, InteractiveElement, IntoElement, ListSizingBehavior,
    ParentElement, Pixels, RenderOnce, ScrollHandle, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, canvas, div, point, px, uniform_list,
};

/// As high as its content while there is room.
fn place(body: impl IntoElement, handle: &(impl ScrollbarHandle + Clone)) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_auto()
        .min_h_0()
        .w_full()
        .child(body)
        .child(Scrollbar::vertical(handle).id("bar"))
}

#[derive(IntoElement)]
pub struct Scroll {
    id: ElementId,
    handle: Option<ScrollHandle>,
    body: Vec<AnyElement>,
}

pub fn scroll(id: impl Into<ElementId>, body: impl IntoElement) -> Scroll {
    Scroll {
        id: id.into(),
        handle: None,
        body: vec![body.into_any_element()],
    }
}

impl Scroll {
    /// For a place that is scrolled from outside.
    pub fn track(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

/// More under the body: a handle can bring each into view.
impl ParentElement for Scroll {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Scroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kept = window.use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new());
        let handle = self.handle.unwrap_or_else(|| kept.read(cx).clone());
        let body = div()
            .id(self.id)
            .test_support()
            .flex_auto()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&handle)
            .children(self.body);
        place(body, &handle)
    }
}

/// Fills a place inside what scrolls, and once that is laid out scrolls `by` what it says of the
/// place and of the view.
pub fn brings(
    handle: ScrollHandle,
    by: fn(Bounds<Pixels>, Bounds<Pixels>) -> Pixels,
) -> impl IntoElement {
    canvas(
        move |place, window, cx| {
            let by = point(px(0.), by(place, handle.bounds()));
            handle.set_offset(handle.offset() - by);
            window.defer(cx, |window, _| window.refresh());
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

type DrawRow = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
pub struct List {
    id: ElementId,
    count: usize,
    handle: Option<UniformListScrollHandle>,
    row: DrawRow,
}

/// Rows of one height, as many as there are.
pub fn list<E: IntoElement>(
    id: impl Into<ElementId>,
    count: usize,
    row: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
) -> List {
    List {
        id: id.into(),
        count,
        handle: None,
        row: Box::new(move |n, window, cx| row(n, window, cx).into_any_element()),
    }
}

impl List {
    /// For a list that brings a row into view.
    pub fn track(mut self, handle: &UniformListScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

impl RenderOnce for List {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let kept =
            window.use_keyed_state(self.id.clone(), cx, |_, _| UniformListScrollHandle::new());
        let handle = self.handle.unwrap_or_else(|| kept.read(cx).clone());
        let row = self.row;
        let rows = uniform_list(self.id, self.count, move |range, window, cx| {
            range.map(|n| row(n, window, cx)).collect::<Vec<_>>()
        })
        .flex_auto()
        .min_h_0()
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .track_scroll(&handle)
        .test_support();
        place(rows, &handle)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ScrollStrategy, TestAppContext};

    use super::*;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn a_long_list_draws_only_the_rows_in_view(cx: &mut TestAppContext) {
        let handle = UniformListScrollHandle::new();
        let tracked = handle.clone();
        let mut cx = stage(cx, move |_, _| {
            let rows = list("rows", 10_000, |n, _, _| {
                div().id(("row", n)).test_support().h(px(20.))
            });
            div()
                .flex()
                .flex_col()
                .h(px(100.))
                .child(rows.track(&tracked))
        });
        cx.update(|w, cx| {
            assert!(w.try_find(("row", 0_usize)).is_some());
            assert!(w.try_find(("row", 50_usize)).is_none());
            handle.scroll_to_item(9_999, ScrollStrategy::Top);
            w.render_frame(cx);
            assert!(w.try_find(("row", 9_999_usize)).is_some());
            assert!(w.try_find(("row", 0_usize)).is_none());
        });
    }
}
