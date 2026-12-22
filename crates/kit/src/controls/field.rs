//! Where a person types: a field of one line, an area that grows, a search.

use std::time::Duration;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::{
    InputAccessibility, InputBaseState, InputEditorStyle, InputMode, InputModeKind,
};
use gpui_kit::{
    AnyElement, App, ElementId, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, Role, SharedString, Styled, Window, div, prelude::FluentBuilder,
    relative,
};

pub use gpui_kit::base::input::{
    InputEvent as FieldEvent, InputState as FieldState, TextareaState as AreaState,
};

use super::{icon_button, ring};
use crate::basis::{Icon, column, small};
use crate::caret::{GLIDE, around};
use crate::theme::{Tone, colors};
use crate::tokens::{height, radius, space, text};

#[derive(IntoElement)]
pub struct Field<M: InputModeKind> {
    id: ElementId,
    state: Entity<InputBaseState<M>>,
    name: SharedString,
    lead: Option<Icon>,
    trail: Option<AnyElement>,
    fault: Option<SharedString>,
    disabled: bool,
    bare: bool,
    glide: Duration,
}

/// `name` is what a screen reader calls it; a label or a placeholder says the same to the eye.
pub fn field<M: InputModeKind>(
    id: impl Into<ElementId>,
    state: &Entity<InputBaseState<M>>,
    name: impl Into<SharedString>,
) -> Field<M> {
    Field {
        id: id.into(),
        state: state.clone(),
        name: name.into(),
        lead: None,
        trail: None,
        fault: None,
        disabled: false,
        bare: false,
        glide: GLIDE,
    }
}

/// A field that narrows a list, with a button that clears it.
pub fn search(
    id: impl Into<ElementId>,
    state: &Entity<FieldState>,
    name: impl Into<SharedString>,
    cx: &App,
) -> Field<InputMode> {
    let empty = state.read(cx).text().len() == 0;
    let typed = state.clone();
    let clear = (!empty).then(|| {
        icon_button("clear", Icon::Close, "Clear").on_click(move |_, window, cx| {
            typed.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        })
    });
    Field {
        lead: Some(Icon::Search),
        trail: clear.map(IntoElement::into_any_element),
        ..field(id, state, name)
    }
}

impl<M: InputModeKind> Field<M> {
    pub fn lead(mut self, icon: Icon) -> Self {
        self.lead = Some(icon);
        self
    }

    pub fn trail(mut self, end: impl IntoElement) -> Self {
        self.trail = Some(end.into_any_element());
        self
    }

    /// What is wrong with the text, under the field.
    pub fn fault(mut self, fault: Option<impl Into<SharedString>>) -> Self {
        self.fault = fault.map(Into::into);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// How long the caret takes to its next place; the gallery compares.
    pub(crate) fn glide(mut self, glide: Duration) -> Self {
        self.glide = glide;
        self
    }

    /// Without a surface and a ring of its own, for a place that is one.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
}

impl<M: InputModeKind> RenderOnce for Field<M> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let many = self.state.read(cx).is_multi_line();
        let role = if many {
            Role::MultilineTextInput
        } else {
            Role::TextInput
        };
        self.state.update(cx, |s, cx| {
            s.set_disabled(self.disabled, cx);
            s.set_accessibility(
                InputAccessibility::new(Some(role)).with_label(Some(self.name.clone())),
            );
        });
        let style = InputEditorStyle {
            foreground: c.ink,
            muted_foreground: c.dim,
            background: c.raised,
            border: c.line(),
            selection: c.runs.opacity(0.3),
            caret: c.ink,
            ..InputEditorStyle::default()
        };
        let focused = self
            .state
            .read(cx)
            .presentation()
            .focus_handle()
            .is_focused(window);
        // The base dims the text of a disabled field itself.
        let shown = if self.disabled { 0.5 } else { 1. };
        let typed = self.state.clone();
        let text = around(
            &self.state,
            self.state.clone(),
            style,
            self.glide,
            window,
            cx,
        );
        let place = div()
            .id(self.id)
            .test_support()
            .flex()
            .w_full()
            .min_w_0()
            .gap(space::SM)
            .text_size(text::body())
            .line_height(relative(1.45))
            .map(|d| match many {
                true => d.items_start().when(!self.bare, |d| d.py(space::SM)),
                false => d.items_center().h(height::field()),
            })
            .when(!self.bare, |d| {
                d.px(space::MD)
                    .bg(c.raised.opacity(shown))
                    .rounded(radius::SM)
            })
            .when(focused && !self.bare, |d| ring(d, c))
            .when(!self.disabled, |d| {
                d.cursor_text()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        typed.update(cx, |s, cx| s.focus(window, cx));
                    })
            })
            .children(
                self.lead
                    .map(|i| div().flex_none().text_color(c.dim.opacity(shown)).child(i)),
            )
            .child(text.flex_1().min_w_0())
            .children(
                self.trail
                    .map(|t| div().flex_none().mr(-space::SM).child(t)),
            );
        column()
            .gap(space::XS)
            .w_full()
            .child(place)
            .children(self.fault.map(|f| small(f).tone(Tone::Bad).wraps()))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::{AppContext, TestAppContext, VisualTestContext};

    use super::*;
    use crate::stage::stage;

    fn typed(
        cx: &mut TestAppContext,
        draw: impl Fn(&Entity<FieldState>, &mut App) -> Field<InputMode> + 'static,
    ) -> (VisualTestContext, Entity<FieldState>) {
        let made = std::rc::Rc::new(std::cell::OnceCell::new());
        let state = made.clone();
        let cx = stage(cx, move |window, cx| {
            let state = made.get_or_init(|| cx.new(|cx| FieldState::new(window, cx)));
            draw(state, cx)
        });
        let state = state.get().unwrap().clone();
        (cx, state)
    }

    #[gpui_kit::test]
    fn a_click_anywhere_in_the_field_lets_one_type(cx: &mut TestAppContext) {
        let (mut cx, state) = typed(cx, |s, _| field("branch", s, "Branch").lead(Icon::Branch));
        cx.update(|w, cx| {
            w.click_at("branch", gpui_kit::point(space::XS, space::XS), cx);
            w.input("feat/x", cx);
            assert_eq!(state.read(cx).value(), "feat/x");
        });
    }

    #[gpui_kit::test]
    fn a_disabled_field_takes_no_text(cx: &mut TestAppContext) {
        let (mut cx, state) = typed(cx, |s, _| field("branch", s, "Branch").disabled(true));
        cx.update(|w, cx| {
            w.click("branch", cx);
            w.input("feat/x", cx);
            assert_eq!(state.read(cx).value(), "");
        });
    }

    #[gpui_kit::test]
    fn clearing_a_search_leaves_the_caret_in_it(cx: &mut TestAppContext) {
        let (mut cx, state) = typed(cx, |s, cx| search("find", s, "Find a file", cx));
        cx.update(|w, cx| {
            assert!(w.try_find("clear").is_none());
            w.click("find", cx);
            w.input("retry", cx);
            w.render_frame(cx);
            w.click("clear", cx);
            w.input("a", cx);
            assert_eq!(state.read(cx).value(), "a");
        });
    }

    #[gpui_kit::test]
    fn a_screen_reader_hears_the_name_and_the_text(cx: &mut TestAppContext) {
        let (mut cx, _) = typed(cx, |s, _| field("branch", s, "Branch"));
        cx.update(|w, cx| {
            w.click("branch", cx);
            w.input("main", cx);
            w.render_frame(cx);
            let heard = w
                .elements()
                .into_iter()
                .find(|e| e.role() == Some(Role::TextInput));
            let heard = heard.unwrap();
            assert_eq!(
                (heard.label(), heard.value()),
                (Some("Branch"), Some("main"))
            );
        });
    }
}
