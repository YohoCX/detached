//! What a conversation is made of besides the words of an agent: a message of one's own, a file
//! that goes with it and a line about what happened.

use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, relative,
};

use crate::Tone;
use crate::basis::{Icon, column, ring_inside, row, small, target, tiny, unfocused};
use crate::controls::{Button, icon_button, once, tip};
use crate::theme::colors;
use crate::tokens::{height, prose, radius, space, width};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Bubble {
    id: ElementId,
    said: SharedString,
    parts: Vec<AnyElement>,
}

/// A message of the person's own. `said` is what a screen reader reads.
pub fn bubble(id: impl Into<ElementId>, said: impl Into<SharedString>) -> Bubble {
    Bubble {
        id: id.into(),
        said: said.into(),
        parts: Vec::new(),
    }
}

impl ParentElement for Bubble {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.parts.extend(elements);
    }
}

impl RenderOnce for Bubble {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        column()
            .id(self.id)
            .test_support()
            .aria_label(self.said)
            .flex_initial()
            .max_w(width::bubble())
            .items_start()
            .px(space::CARD)
            .py(space::ROW)
            .rounded(radius::CARD)
            .bg(colors(cx).bub)
            .text_size(prose::body())
            .line_height(relative(prose::LEADING))
            .children(self.parts)
    }
}

#[derive(IntoElement)]
pub struct Held {
    id: ElementId,
    name: SharedString,
    icon: Icon,
    tone: Tone,
    tip: Option<SharedString>,
    remove: Option<Button>,
    on_click: Option<Click>,
}

/// A file or a long text that goes with a message.
pub fn held(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Held {
    Held {
        id: id.into(),
        name: name.into(),
        icon: Icon::File,
        tone: Tone::Ink,
        tip: None,
        remove: None,
        on_click: None,
    }
}

impl Held {
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }

    pub fn on_remove(
        mut self,
        id: impl Into<ElementId>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let name = format!("Remove {}", self.name);
        self.remove = Some(icon_button(id, Icon::Close, name).on_click(once(f)));
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(once(f)));
        self
    }
}

impl RenderOnce for Held {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let color = self.tone.color(cx);
        let pressed = self.on_click.is_some();
        let word = unfocused(Base::new(self.id))
            .accessibility_label(self.name.clone())
            .min_w_0()
            .h_full()
            .gap(space::XS)
            .rounded_full()
            .text_color(color)
            .focusable(pressed)
            .focus_visible(|s| ring_inside(s, c))
            .children(pressed.then(|| target(None, Some(self.name.clone()))))
            .child(div().flex_none().child(self.icon))
            .child(small(self.name).strong())
            .when_some(self.tip, |b, t| {
                b.aria_description(t.clone()).tooltip(tip(t))
            })
            .when_some(self.on_click, |b, f| b.cursor_pointer().on_click(f));
        row()
            .flex_none()
            .h(height::control())
            .max_w(width::tag() * 1.5)
            .pl(space::ICON)
            .pr(if self.remove.is_some() {
                space::XS
            } else {
                space::SM
            })
            .gap(space::XS)
            .rounded_full()
            .bg(c.at)
            .child(word)
            .children(self.remove)
    }
}

#[derive(IntoElement)]
pub struct Happened {
    id: ElementId,
    text: SharedString,
    tone: Tone,
    actions: Vec<Button>,
}

/// One quiet line about what happened around the talk, or a red one about what failed.
pub fn happened(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Happened {
    Happened {
        id: id.into(),
        text: text.into(),
        tone: Tone::Faint,
        actions: Vec::new(),
    }
}

impl Happened {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn action(mut self, action: Button) -> Self {
        self.actions.push(action);
        self
    }
}

impl RenderOnce for Happened {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        row()
            .id(self.id)
            .test_support()
            .aria_label(self.text.clone())
            .w_full()
            .min_h(height::row())
            .child(tiny(self.text).tone(self.tone).wraps())
            .children(self.actions)
    }
}
