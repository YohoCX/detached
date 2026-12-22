//! The words that come up under the pointer.

use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, Window,
};

use crate::basis::{panel, small};
use crate::tokens::{TIP, radius, space};

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .px(space::WORDS)
            .py(space::XS)
            .rounded(radius::PANE)
            .max_w(TIP)
            .child(small(self.0.clone()).wraps())
    }
}

/// For `.tooltip(...)` of any element.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// Whether `text` does not fit into `most` and needs a tip with all of it.
pub(crate) fn wider(text: &SharedString, size: Pixels, most: Pixels, window: &Window) -> bool {
    let run = window.text_style().to_run(text.len());
    let line = (window.text_system()).shape_line(text.clone(), size, &[run], None);
    line.width() > most
}
