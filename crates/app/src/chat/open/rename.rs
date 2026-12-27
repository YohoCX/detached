//! The sheet that gives a chat another title.

use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, Subscription, Window, div,
};
use kernel::calls::Scope;
use kit::controls::{FieldState, button, field};
use kit::input::Enter;
use kit::patterns::sheet;

use crate::window;

struct Rename {
    scope: Scope,
    id: String,
    title: Entity<FieldState>,
    _seen: Subscription,
}

pub(super) fn ask(scope: Scope, id: String, was: &str, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let title = cx.new(|cx| FieldState::new(window, cx).default_value(was.to_owned()));
        title.update(cx, |title, cx| title.select_all(window, cx));
        Rename {
            _seen: cx.observe(&title, |_, _, cx| cx.notify()),
            scope,
            id,
            title,
        }
    });
    window::float("chat.rename", form, window, cx);
}

impl Rename {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let done = self.scope.retitle_chat(cx, self.id.clone(), title);
        crate::util::notice_failure(done, cx);
        window::sink(window, cx);
    }
}

impl Render for Rename {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.title.read(cx).value().trim().is_empty();
        let face = sheet("chat.rename", "Rename the chat", |w, cx| {
            window::sink(w, cx)
        })
        .first(&self.title.focus_handle(cx))
        .child(field("chat.rename.title", &self.title, "Title"))
        .act(button("chat.rename.cancel", "Cancel").on_click(|_, w, cx| window::sink(w, cx)))
        .act(
            button("chat.rename.go", "Rename")
                .main()
                .grey(empty.then_some("Give it a name first"))
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
        );
        div()
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.save(window, cx);
                cx.stop_propagation();
            }))
            .child(face)
    }
}
