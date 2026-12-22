//! Copies a text and says so for a moment.

use std::time::Duration;

use gpui_kit::{
    App, ClipboardItem, ElementId, IntoElement, RenderOnce, SharedString, Task, Window,
};

use super::icon_button;
use crate::basis::Icon;

const SAID_FOR: Duration = Duration::from_millis(1500);

#[derive(IntoElement)]
pub struct Copy {
    id: ElementId,
    name: SharedString,
    text: SharedString,
}

/// `name` says what is copied, as in "Copy the code".
pub fn copy(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> Copy {
    Copy {
        id: id.into(),
        name: name.into(),
        text: text.into(),
    }
}

impl RenderOnce for Copy {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let said = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<Task<()>>);
        let (icon, name) = match said.read(cx).is_some() {
            true => (Icon::Check, "Copied".into()),
            false => (Icon::Copy, self.name),
        };
        icon_button(self.id, icon, name).on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(self.text.to_string()));
            said.update(cx, |said, cx| {
                *said = Some(cx.spawn(async move |said, cx| {
                    cx.background_executor().timer(SAID_FOR).await;
                    said.update(cx, |said, cx| {
                        *said = None;
                        cx.notify();
                    })
                    .ok();
                }));
                cx.notify();
            });
        })
    }
}
