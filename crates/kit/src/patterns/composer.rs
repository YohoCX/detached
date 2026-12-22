//! Where a message to an agent is written: a frame with a well for the text. What waits to be sent
//! or where the work goes stands over the well, what the agent is under it.

use std::rc::Rc;

use gpui_kit::base::input::Textarea;
use gpui_kit::base::{Button as Base, TestSupportExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Entity, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder,
};

use crate::basis::{Icon, column, lifted, row, small, sunk};
use crate::caret::{GLIDE, around};
use crate::controls::{AreaState, edits, look, ring, send};
use crate::theme::{Colors, colors};
use crate::tokens::{height, radius, space, text};

/// The sign before a name in the text, by the mark's id: the state of an agent, a drawing.
type Sign = Rc<dyn Fn(&str) -> AnyElement>;
type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Act = Rc<dyn Fn(Sent, &mut Window, &mut App)>;

/// What a press on a button of a message asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// To an agent that is free, or to the queue of one that works.
    Next,
    /// To an agent in the middle of its work.
    Now,
    Stop,
}

#[derive(IntoElement)]
pub struct Composer {
    id: ElementId,
    state: Entity<AreaState>,
    sign: Sign,
    works: bool,
    over: Vec<AnyElement>,
    lead: Vec<AnyElement>,
    trail: Vec<AnyElement>,
    on_sent: Option<Act>,
}

pub fn composer(
    id: impl Into<ElementId>,
    state: &Entity<AreaState>,
    sign: impl Fn(&str) -> AnyElement + 'static,
) -> Composer {
    Composer {
        id: id.into(),
        state: state.clone(),
        sign: Rc::new(sign),
        works: false,
        over: Vec::new(),
        lead: Vec::new(),
        trail: Vec::new(),
        on_sent: None,
    }
}

impl Composer {
    /// The agent works: a message waits its turn or goes at once, and no message stops it.
    pub fn works(mut self, works: bool) -> Self {
        self.works = works;
        self
    }

    /// Over the text: messages that wait, or where new work goes.
    pub fn over(mut self, part: impl IntoElement) -> Self {
        self.over.push(part.into_any_element());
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

    pub fn on_sent(mut self, f: impl Fn(Sent, &mut Window, &mut App) + 'static) -> Self {
        self.on_sent = Some(Rc::new(f));
        self
    }
}

/// A name in the text: flat, as it is read and not pressed.
fn mark(sign: AnyElement, label: SharedString, picked: bool, c: Colors) -> AnyElement {
    let under = if picked {
        c.selection()
    } else {
        c.runs.opacity(0.16)
    };
    row()
        .flex_none()
        .h(height::message() - space::XS)
        .pl(space::XS)
        .pr(space::ICON)
        .gap(space::XS)
        .rounded(radius::XS)
        .bg(under)
        .child(div().flex_none().text_color(c.runs).child(sign))
        .child(label)
        .into_any_element()
}

impl RenderOnce for Composer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let state = self.state.read(cx);
        let empty = state.text().len() == 0;
        let focused = state.focus_handle(cx).is_focused(window);
        let sign = self.sign;
        let area = Textarea::new(&self.state).token(move |t, _, _| {
            let sign = sign(t.token().id());
            mark(sign, t.token().label().clone(), t.is_selected(), c)
        });
        let written = around(&self.state, area, look(c, c.well()), GLIDE, window, cx)
            .w_full()
            .text_size(text::message())
            .line_height(height::message());
        let written = edits(&self.state, written, window, cx);
        let typed = self.state.clone();
        let well = sunk(div(), c)
            .w_full()
            .px(space::MD)
            .py(space::WORDS)
            .rounded(radius::MD)
            .when(focused, |d| d.border_color(c.ink.opacity(0.32)))
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                typed.update(cx, |s, cx| s.focus(window, cx));
            })
            .child(written);
        let act = |what| {
            let f = self.on_sent.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                if let Some(f) = &f {
                    f(what, window, cx);
                }
            }
        };
        let foot = row()
            .gap(space::XS)
            .children(self.lead)
            .child(div().flex_1());
        let foot = foot.children(self.trail).child(div().w(space::XS));
        let foot = match (self.works, empty) {
            (true, true) => foot.child(
                send("stop", "Stop", "secondary-.")
                    .busy()
                    .on_click(act(Sent::Stop)),
            ),
            (true, false) => foot
                .child(
                    send("now", "Now", "secondary-enter")
                        .plain()
                        .on_click(act(Sent::Now)),
                )
                .child(send("send", "Queue", "enter").on_click(act(Sent::Next))),
            (false, _) => foot.child(
                send("send", "Send", "enter")
                    .disabled(empty)
                    .on_click(act(Sent::Next)),
            ),
        };
        // White on white has no depth, so a light frame is darker than the page.
        let frame = if c.dark() { c.raised } else { c.ground };
        lifted(column(), frame, 10., c)
            .id(self.id)
            .test_support()
            .w_full()
            .gap(space::ICON)
            .p(space::ICON)
            .rounded(radius::XL)
            .children(self.over)
            .child(well)
            .child(foot)
    }
}

#[derive(IntoElement)]
pub struct Agent {
    id: ElementId,
    model: SharedString,
    how: SharedString,
    on_click: Option<Click>,
}

/// Who answers and how, in one button: the model, then its effort and what it may do.
pub fn agent(
    id: impl Into<ElementId>,
    model: impl Into<SharedString>,
    how: impl Into<SharedString>,
) -> Agent {
    Agent {
        id: id.into(),
        model: model.into(),
        how: how.into(),
        on_click: None,
    }
}

impl Agent {
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Agent {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        Base::new(self.id)
            .accessibility_label(format!("{}, {}", self.model, self.how))
            .min_w_0()
            .h(height::control())
            .px(space::SM)
            .gap(space::ICON)
            .rounded(radius::SM)
            .cursor_pointer()
            .hover(|s| s.bg(c.fill))
            .active(|s| s.opacity(0.7))
            .focus_visible(|s| ring(s, c))
            .child(div().flex_none().child(small(self.model)))
            .child(small(self.how).dim())
            .child(div().flex_none().text_color(c.dim).child(Icon::Down))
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
    fn its_buttons_follow_the_agent_and_the_text(cx: &mut TestAppContext) {
        let (works, last) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(None)));
        let area = Rc::new(Cell::new(None));
        let (now, sent, out) = (works.clone(), last.clone(), area.clone());
        let mut cx = stage(cx, move |window, cx| {
            let state = window.use_keyed_state("text", cx, AreaState::new);
            out.set(Some(state.clone()));
            let sent = sent.clone();
            let field = composer("message", &state, |_| div().into_any_element())
                .works(now.get())
                .on_sent(move |what, _, _| sent.set(Some(what)));
            div().w(px(500.)).child(field)
        });
        let mut press = |id: &'static str| {
            cx.update(|w, _| w.refresh());
            settle(&mut cx);
            cx.update(|w, cx| w.click(id, cx));
            last.take()
        };
        assert_eq!(press("send"), None);
        works.set(true);
        assert_eq!(press("stop"), Some(Sent::Stop));
        let state = area.take().unwrap();
        cx.update(|w, cx| state.update(cx, |s, cx| s.set_value("Go on", w, cx)));
        let mut press = |id: &'static str| {
            cx.update(|w, _| w.refresh());
            settle(&mut cx);
            cx.update(|w, cx| w.click(id, cx));
            last.take()
        };
        assert_eq!(press("now"), Some(Sent::Now));
        assert_eq!(press("send"), Some(Sent::Next));
        works.set(false);
        assert_eq!(press("send"), Some(Sent::Next));
    }
}
