//! The lines a program wrote, in the letters of code. Long ones scroll sideways.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Div, ElementId, IntoElement, ListHorizontalSizingBehavior, ParentElement, Pixels, Styled,
    UniformListScrollHandle, Window, uniform_list,
};

use crate::basis::column;
use crate::theme::{colors, theme};
use crate::tokens::{height, space, text as size};

/// Scroll state for a growing log: begins at the end and follows new lines while the end stays in view.
pub struct LogList {
    scroll: UniformListScrollHandle,
    stick: bool,
    offset: Pixels,
    count: usize,
}

impl Default for LogList {
    fn default() -> Self {
        Self::new()
    }
}

impl LogList {
    pub fn new() -> Self {
        Self {
            scroll: UniformListScrollHandle::new(),
            stick: true,
            offset: Pixels::ZERO,
            count: 0,
        }
    }

    /// Starts over for a different log, following its end again.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn following(&self) -> bool {
        self.stick
    }

    /// Jumps to the end and resumes following new lines.
    pub fn follow(&mut self) {
        self.offset = self.scroll.0.borrow().base_handle.offset().y;
        self.stick = true;
        self.scroll.scroll_to_bottom();
    }

    /// Updates whether the end is in view after a user scroll.
    pub fn track(&mut self) {
        let (at, max) = {
            let s = self.scroll.0.borrow();
            (s.base_handle.offset().y, s.base_handle.max_offset().y)
        };
        if at != self.offset {
            (self.offset, self.stick) = (at, -at >= max - space::XS);
        }
    }

    /// Tracks scroll position and scrolls to the end when `count` changes while following.
    pub fn sync(&mut self, count: usize) {
        if count == 0 {
            if self.count != 0 {
                self.reset();
            }
            return;
        }
        self.track();
        if count != self.count {
            self.count = count;
            if self.stick {
                self.scroll.scroll_to_bottom();
            }
        }
    }

    pub fn view<E: IntoElement + 'static>(
        &self,
        id: impl Into<ElementId>,
        size: (usize, usize),
        line: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
        cx: &App,
    ) -> Div {
        log(id, size, &self.scroll, line, cx)
    }
}

/// `count` lines, each drawn by `line` as high as `height::line`; the place is as wide as the line
/// `widest`. It fills what it stands in.
pub fn log<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    (count, widest): (usize, usize),
    scroll: &UniformListScrollHandle,
    line: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
    cx: &App,
) -> Div {
    let lines = uniform_list(id, count, move |range, window, cx| {
        range.map(|n| line(n, window, cx)).collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .with_width_from_item(Some(widest))
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .test_support()
    .flex_1()
    .min_h_0();
    column()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap_0()
        .p(space::SM)
        .text_color(colors(cx).t1)
        .font_family(theme(cx).mono.clone())
        .text_size(size::code())
        .line_height(height::line())
        .whitespace_nowrap()
        .overflow_hidden()
        .child(lines)
}
