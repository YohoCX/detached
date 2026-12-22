//! A button that copies a text and says so for a moment.

use std::time::Duration;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, ClipboardItem, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Task, Window, prelude::FluentBuilder,
};

use super::key_hints::HintClick;
use super::theme::{control, text, theme};
use super::{Icon, icon_button, icon_slot, titled};

const SAID_FOR: Duration = Duration::from_millis(1500);

#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    tip: &'static str,
    text: SharedString,
    word: Option<&'static str>,
}

/// An icon that copies `text`; `tip` says what it copies.
pub fn copy_button(
    id: impl Into<ElementId>,
    tip: &'static str,
    text: impl Into<SharedString>,
) -> CopyButton {
    CopyButton {
        id: id.into(),
        tip,
        text: text.into(),
        word: None,
    }
}

impl CopyButton {
    /// Spells `word` beside the icon.
    pub fn word(mut self, word: &'static str) -> Self {
        self.word = Some(word);
        self
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let said = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<Task<()>>);
        let copied = said.read(cx).is_some();
        let icon = if copied { Icon::Check } else { Icon::Copy };
        let color = if copied {
            theme(cx).success
        } else {
            theme(cx).muted
        };
        let text = self.text;
        titled(
            icon_button(self.id, icon_slot(icon.size(control::SMALL_ICON)), cx),
            if copied { "Copied" } else { self.tip },
        )
        .test_support()
        .flex_none()
        .h(super::theme::chat::status())
        .text_color(color)
        .text_size(text::small())
        .when_some(self.word, |b, word| {
            b.px(super::space::SM)
                .gap(super::space::XS)
                .child(if copied { "Copied" } else { word })
        })
        .on_hint_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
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
