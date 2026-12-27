//! The round button of a message: it sends, or stops what runs.

use gpui_kit::base::Button as Base;
use gpui_kit::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};

use super::tip;
use crate::basis::{Icon, focus_of, ring, target};
use crate::theme::colors;
use crate::tokens::{ICON_SEND, height};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Send {
    id: ElementId,
    icon: Icon,
    name: SharedString,
    disabled: bool,
    tip: Option<SharedString>,
    on_click: Option<Click>,
}

/// `name` is read out and comes up under the pointer.
pub fn send(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Send {
    Send {
        id: id.into(),
        icon: Icon::Up,
        name: name.into(),
        disabled: false,
        tip: None,
        on_click: None,
    }
}

/// What `send` turns into while there is something to stop.
pub fn stop(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Send {
    Send {
        icon: Icon::Stop,
        ..send(id, name)
    }
}

impl Send {
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Why it is off; it comes up in place of the name.
    pub fn tip(mut self, why: impl Into<SharedString>) -> Self {
        self.tip = Some(why.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Send {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let size = height::send();
        let focus = focus_of(&self.id, window, cx);
        let ring = ring(&focus, size / 2., window, cx);
        Base::new(self.id)
            .accessibility_label(self.name.clone())
            .disabled(self.disabled)
            .track_focus(&focus)
            .flex_none()
            .size(size)
            .rounded_full()
            .bg(c.pri)
            .text_color(c.onpri)
            .when(self.disabled, |b| b.opacity(0.35))
            .when(!self.disabled, |b| {
                b.cursor_pointer().hover(|s| s.bg(c.pri2))
            })
            .children(ring)
            .children((!self.disabled).then(|| target(None, Some(self.name.clone()))))
            .child(self.icon.size(ICON_SEND))
            .when_some(self.tip.clone(), |b, why| b.aria_description(why))
            .tooltip(tip(self.tip.unwrap_or(self.name)))
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}
