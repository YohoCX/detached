//! The words that come up under the pointer.

use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window,
};

use crate::basis::{panel, small};
use crate::tokens::{TIP, space};

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .px(space::SM)
            .py(space::XS)
            .max_w(TIP)
            .child(small(self.0.clone()).wraps())
    }
}

/// For `.tooltip(...)` of any element.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}
