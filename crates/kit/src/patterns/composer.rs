//! Where a message to an agent is written. Agents, machines, repos and files stand in its text as
//! marks.

use std::rc::Rc;

use gpui_kit::base::input::Textarea;
use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, body, column, glint, lifted, lit, row};
use crate::caret::{GLIDE, around};
use crate::controls::{AreaState, Turn, edits, look, ring, send};
use crate::theme::{Colors, colors};
use crate::tokens::{ICON, LONE, height, radius, space, text};

/// How a mark with this id is drawn: its icon, and its color when it has one of its own.
type Drawn = Rc<dyn Fn(&str) -> (Icon, Option<Hsla>)>;
type Act = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Composer {
    id: ElementId,
    state: Entity<AreaState>,
    marks: Drawn,
    works: bool,
    lead: Vec<AnyElement>,
    trail: Vec<AnyElement>,
    on_send: Option<Act>,
}

pub fn composer(
    id: impl Into<ElementId>,
    state: &Entity<AreaState>,
    marks: impl Fn(&str) -> (Icon, Option<Hsla>) + 'static,
) -> Composer {
    Composer {
        id: id.into(),
        state: state.clone(),
        marks: Rc::new(marks),
        works: false,
        lead: Vec::new(),
        trail: Vec::new(),
        on_send: None,
    }
}

impl Composer {
    /// The agent works, so an empty message has a button that stops it.
    pub fn works(mut self, works: bool) -> Self {
        self.works = works;
        self
    }

    pub fn lead(mut self, tool: impl IntoElement) -> Self {
        self.lead.push(tool.into_any_element());
        self
    }

    pub fn trail(mut self, tool: impl IntoElement) -> Self {
        self.trail.push(tool.into_any_element());
        self
    }

    /// Sends the message, or stops the agent when there is none.
    pub fn on_send(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_send = Some(Box::new(f));
        self
    }
}

fn mark(
    icon: Icon,
    tint: Option<Hsla>,
    label: SharedString,
    picked: bool,
    c: Colors,
) -> AnyElement {
    let under = if picked { c.selection() } else { c.fill };
    row()
        .flex_none()
        .h(height::message() - space::XS)
        .px(space::ICON)
        .gap(space::ICON)
        .rounded(radius::MD)
        .bg(lit(under, 0.012))
        .shadow(vec![glint(0.07)])
        .child(
            div()
                .flex_none()
                .text_color(tint.unwrap_or(c.ink))
                .child(icon.size(ICON)),
        )
        .child(label)
        .into_any_element()
}

impl RenderOnce for Composer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let state = self.state.read(cx);
        let turn = match (state.text().len(), self.works) {
            (0, true) => Turn::Works,
            (0, false) => Turn::Empty,
            _ => Turn::Ready,
        };
        let focused = state.focus_handle(cx).is_focused(window);
        let marks = self.marks;
        let area = Textarea::new(&self.state).token(move |t, _, _| {
            let (icon, tint) = marks(t.token().id());
            mark(icon, tint, t.token().label().clone(), t.is_selected(), c)
        });
        let written = around(&self.state, area, look(c, c.raised), GLIDE, window, cx)
            .w_full()
            .px(space::SM)
            .text_size(text::message())
            .line_height(height::message());
        let typed = self.state.clone();
        let written = edits(&self.state, written, window, cx);
        let tools = row()
            .gap(space::XS)
            .children(self.lead)
            .child(div().flex_1())
            .children(self.trail)
            .child(div().w(space::XS))
            .child(send("send", turn).when_some(self.on_send, |b, f| b.on_click(f)));
        lifted(column(), c.raised, 12., c)
            .id(self.id)
            .test_support()
            .w_full()
            .gap(space::MD)
            .p(space::MD)
            .rounded(radius::XL)
            .when(focused, |d| d.border_color(c.ink.opacity(0.28)))
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                typed.update(cx, |s, cx| s.focus(window, cx));
            })
            .child(written)
            .child(tools)
    }
}

#[derive(IntoElement)]
pub struct Engine {
    id: ElementId,
    icon: Icon,
    tint: Hsla,
    name: SharedString,
    effort: SharedString,
    on_click: Option<Act>,
}

/// Which model answers and how hard it thinks: its mark and plain words.
pub fn engine(
    id: impl Into<ElementId>,
    icon: Icon,
    tint: Hsla,
    name: impl Into<SharedString>,
    effort: impl Into<SharedString>,
) -> Engine {
    Engine {
        id: id.into(),
        icon,
        tint,
        name: name.into(),
        effort: effort.into(),
        on_click: None,
    }
}

impl Engine {
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Engine {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        Base::new(self.id)
            .accessibility_label(format!("{}, {}", self.name, self.effort))
            .flex_none()
            .h(height::round())
            .px(space::SM)
            .gap(space::ICON)
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(c.fill))
            .active(|s| s.opacity(0.7))
            .focus_visible(|s| ring(s, c))
            .child(div().text_color(self.tint).child(self.icon.size(LONE)))
            .child(body(self.name))
            .child(body(self.effort).dim())
            .when_some(self.on_click, |b, f| b.on_click(f))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::stage::{settle, stage};

    #[gpui_kit::test]
    fn the_button_sends_what_is_written_and_stops_what_works(cx: &mut TestAppContext) {
        let (works, clicks) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
        let area = Rc::new(Cell::new(None));
        let (now, count, out) = (works.clone(), clicks.clone(), area.clone());
        let mut cx = stage(cx, move |window, cx| {
            let state = window.use_keyed_state("text", cx, AreaState::new);
            out.set(Some(state.clone()));
            let count = count.clone();
            let field = composer("message", &state, |_| (Icon::Repo, None))
                .works(now.get())
                .on_send(move |_, _, _| count.set(count.get() + 1));
            div().w(px(500.)).child(field)
        });
        cx.update(|w, cx| w.click("send", cx));
        assert_eq!(clicks.get(), 0);
        works.set(true);
        cx.update(|w, _| w.refresh());
        settle(&mut cx);
        cx.update(|w, cx| w.click("send", cx));
        assert_eq!(clicks.get(), 1);
        works.set(false);
        let area = area.take().unwrap();
        cx.update(|w, cx| area.update(cx, |s, cx| s.set_value("Go on", w, cx)));
        settle(&mut cx);
        cx.update(|w, cx| w.click("send", cx));
        assert_eq!(clicks.get(), 2);
    }
}
