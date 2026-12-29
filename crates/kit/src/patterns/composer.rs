//! Where a message to an agent is written. What waits to be sent or where the work goes stands over
//! it, who answers and how in its foot.

use std::rc::Rc;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::{InputAccessibility, Textarea};
use gpui_kit::{
    AnyElement, App, BoxShadow, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, RenderOnce, Role, SharedString, Styled, Window, black, div,
    prelude::FluentBuilder,
};

use crate::basis::{Press, column, edged, row, shade, target};
use crate::caret::{GLIDE, around};
use crate::controls::{AreaState, button, chord, edits, look, send, stop};
use crate::theme::{Colors, colors};
use crate::tokens::{height, radius, space, text, width};

/// The sign before a name in the text, by the mark's id: the state of an agent, a drawing.
type Sign = Rc<dyn Fn(&str) -> AnyElement>;
type Act = Rc<dyn Fn(Sent, &mut Window, &mut App)>;

/// What a press on a button of a message asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// To an agent that is free, or to the queue of one that works.
    Next,
    /// To an agent in the middle of its work: a press with Cmd or Ctrl.
    Now,
    Stop,
}

#[derive(IntoElement)]
pub struct Composer {
    id: ElementId,
    state: Entity<AreaState>,
    sign: Sign,
    works: bool,
    stopping: bool,
    holds: bool,
    off: bool,
    buttons: [ElementId; 2],
    says: Option<SharedString>,
    tip: Option<SharedString>,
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
        stopping: false,
        holds: false,
        off: false,
        buttons: ["send".into(), "stop".into()],
        says: None,
        tip: None,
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

    /// The agent was told to stop and has not yet.
    pub fn stopping(mut self, stopping: bool) -> Self {
        self.stopping = stopping;
        self
    }

    /// There is something to send besides the text.
    pub fn holds(mut self, holds: bool) -> Self {
        self.holds = holds;
        self
    }

    /// Nothing can be sent now, whatever is written.
    pub fn disabled(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// The ids of Send and Stop.
    pub fn buttons(mut self, send: impl Into<ElementId>, stop: impl Into<ElementId>) -> Self {
        self.buttons = [send.into(), stop.into()];
        self
    }

    /// The button in words in the place of the round one: what is sent begins something.
    pub fn says(mut self, words: impl Into<SharedString>) -> Self {
        self.says = Some(words.into());
        self
    }

    /// Why the button in words cannot be pressed.
    pub fn tip(mut self, why: impl Into<SharedString>) -> Self {
        self.tip = Some(why.into());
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

/// A name in the text.
fn mark(sign: AnyElement, label: SharedString, picked: bool, c: Colors) -> AnyElement {
    row()
        .flex_none()
        .h(height::tag())
        .pl(space::ICON)
        .pr(space::SM)
        .gap(space::XS)
        .rounded_full()
        .bg(if picked { c.selection() } else { c.at })
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_none().child(sign))
        .child(label)
        .into_any_element()
}

impl RenderOnce for Composer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let text = self.state.read(cx).text().to_string();
        let empty = !self.holds && text.trim().is_empty();
        let [send_id, stop_id] = self.buttons;
        self.state.update(cx, |s, _| {
            let role = Some(Role::MultilineTextInput);
            s.set_accessibility(InputAccessibility::new(role).with_label(Some("Message".into())));
        });
        let sign = self.sign;
        let area = Textarea::new(&self.state).token(move |t, _, _| {
            let sign = sign(t.token().id());
            mark(sign, t.token().label().clone(), t.is_selected(), c)
        });
        let written = around(&self.state, area, look(c, c.input), GLIDE, window, cx)
            .w_full()
            .text_size(text::body())
            .line_height(height::message());
        let written = edits(&self.state, written, None, window, cx);
        let typed = self.state.clone();
        let focus = self.state;
        let focus: Press = Rc::new(move |_, window, cx| {
            focus.update(cx, |s, cx| s.focus(window, cx));
        });
        let written = div()
            .relative()
            .w_full()
            .px(space::LG)
            .pt(space::INPUT)
            .pb(space::LG + space::XS)
            .cursor_text()
            .child(target(Some(focus), Some("Message".into())))
            .child(written);
        let act = self.on_sent.unwrap_or_else(|| Rc::new(|_, _, _| {}));
        let first = || empty.then(|| "Write something first".into());
        let why = self.tip.or_else(first);
        let end = match (self.says, self.works, empty) {
            (Some(words), ..) => button(send_id, words)
                .main()
                .when_some(why, |b, why| b.tip(why))
                .disabled(empty || self.off)
                .on_click(move |_, window, cx| act(Sent::Next, window, cx))
                .into_any_element(),
            (None, true, true) if self.stopping => {
                stop(stop_id, "Stopping…").disabled(true).into_any_element()
            }
            (None, true, true) => stop(stop_id, "Stop")
                .on_click(move |_, window, cx| act(Sent::Stop, window, cx))
                .into_any_element(),
            (None, works, _) => {
                let name = match works {
                    true => format!("Queue, or now with {}", chord("secondary-enter", cx)),
                    false => "Send".into(),
                };
                send(send_id, name)
                    .disabled(empty || self.off)
                    .when_some(why, |b, why| b.tip(why))
                    .on_click(move |e, window, cx| {
                        let now = works && e.modifiers().secondary(cx);
                        act(if now { Sent::Now } else { Sent::Next }, window, cx);
                    })
                    .into_any_element()
            }
        };
        let part = || row().gap(space::XS / 2.);
        let end = div().flex_none().ml(space::ICON).child(end);
        // The end goes under the rest where one line is too narrow for both.
        let foot = part()
            .flex_wrap()
            .px(space::ROW)
            .pb(space::ROW)
            .child(
                part()
                    .flex_1()
                    .min_w(width::letters(14))
                    .children(self.lead),
            )
            .child(part().flex_none().ml_auto().children(self.trail).child(end));
        let frame = edged(column(), if c.dark() { c.line } else { c.ring })
            .id(self.id)
            .test_support()
            .w_full()
            .gap_0()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                typed.update(cx, |s, cx| s.focus(window, cx));
                // What it stands in would take the focus next.
                window.prevent_default();
            })
            .rounded(radius::INPUT)
            .bg(c.input)
            .when(c.grounded || !c.dark(), |d| d.shadow(vec![float(c)]))
            .child(written)
            .child(foot);
        column()
            .w_full()
            .gap(space::XS)
            .children(
                (!self.over.is_empty()).then(|| column().gap_0().px(space::SM).children(self.over)),
            )
            .child(frame)
    }
}

/// Barely there on a plain page, deeper over a ground.
fn float(c: Colors) -> BoxShadow {
    match c.grounded {
        true => shade(
            black().opacity(if c.dark() { 0.65 } else { 0.2 }),
            12.,
            14.,
            -14.,
        ),
        false => shade(black().opacity(0.08), 2., 4., -2.),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Modifiers, TestAppContext, px};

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
        assert_eq!(press("send"), Some(Sent::Next));
        works.set(false);
        assert_eq!(press("send"), Some(Sent::Next));
        works.set(true);
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click_with_modifiers("send", Modifiers::secondary_key(cx), cx);
        });
        assert_eq!(last.take(), Some(Sent::Now));
    }
}
