//! One line about the whole place, and what can be done about it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::Tone;
use crate::basis::{edged, row, small};
use crate::controls::{Button, signal};
use crate::theme::colors;
use crate::tokens::{height, radius, space};

#[derive(IntoElement)]
pub struct Banner {
    id: ElementId,
    text: SharedString,
    tone: Tone,
    buttons: Vec<Button>,
}

pub fn banner(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Banner {
    Banner {
        id: id.into(),
        text: text.into(),
        tone: Tone::Dim,
        buttons: Vec::new(),
    }
}

impl Banner {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn button(mut self, button: Button) -> Self {
        self.buttons.push(button);
        self
    }
}

impl RenderOnce for Banner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        edged(row(), c.line)
            .bg(c.card)
            .id(self.id)
            .test_support()
            .role(match self.tone {
                Tone::Bad => Role::Alert,
                _ => Role::Status,
            })
            .aria_label(self.text.clone())
            .w_full()
            .min_h(height::head() - space::SM)
            .pl(space::MD)
            .pr(space::ICON)
            .py(space::XS)
            .rounded(radius::CARD)
            .child(signal(self.tone, cx))
            // A narrow window wraps it, since a warning cut off says nothing.
            .child(div().flex_1().min_w_0().child(small(self.text).wraps()))
            .child(row().flex_none().children(self.buttons))
    }
}
