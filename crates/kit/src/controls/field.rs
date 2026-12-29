//! Where a person types: a field of one line, an area that grows, a search.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::TestSupportExt;
use gpui_kit::base::input::{
    Copy, Cut, InputAccessibility, InputBaseState, InputContent, InputEditorStyle, InputMode,
    InputModeKind, Paste, Redo, SelectAll, Undo,
};
use gpui_kit::{
    Action, AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, Role, SharedString,
    Styled, Window, div, prelude::FluentBuilder,
};

pub use gpui_kit::base::input::{
    InputEvent as FieldEvent, InputState as FieldState, TextareaState as AreaState,
};

use super::menu::ContextMenu;
use super::{Menu, context_menu, icon_button, item, menu};
use crate::basis::{Icon, Press, column, edged, small, target};
use crate::caret::{GLIDE, around};
use crate::theme::{Colors, Tone, colors};
use crate::tokens::{HAIR, height, radius, space, text};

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

/// Gives the keyboard to a field with the caret after its words, to go on with them.
pub fn go_on<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |state, cx| {
        to_end(state, cx);
        state.focus(window, cx);
    });
}

/// Puts `words` into a field with the caret after them.
pub fn fill<M: InputModeKind>(
    state: &mut InputBaseState<M>,
    words: impl Into<InputContent>,
    window: &mut Window,
    cx: &mut Context<InputBaseState<M>>,
) {
    state.set_value(words, window, cx);
    to_end(state, cx);
}

/// Empties a field once what stood in it was `sent`, unless other words stand there by now.
pub fn clear_if<M: InputModeKind>(
    field: &Entity<InputBaseState<M>>,
    sent: &str,
    window: &mut Window,
    cx: &mut App,
) {
    field.update(cx, |field, cx| {
        if field.value().trim() == sent.trim() {
            field.set_value("", window, cx);
        }
    });
}

fn to_end<M: InputModeKind>(state: &mut InputBaseState<M>, cx: &mut Context<InputBaseState<M>>) {
    let end = state.text().len();
    state.set_selected_range(end..end, cx);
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

    pub(crate) fn focus(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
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

/// Adds to a menu what its place alone can do.
pub(crate) type More = Rc<dyn Fn(Menu, &mut App) -> Menu>;

/// `text`, which shows `state`, with a menu for what can be done to a text.
pub(crate) fn edits<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    text: impl IntoElement,
    more: Option<More>,
    window: &mut Window,
    cx: &mut App,
) -> ContextMenu {
    let id = ("edits", state.entity_id());
    let of = state.clone();
    // The selection stays in sight while the menu has the keyboard.
    let focus = window.use_keyed_state(id, cx, |_, cx| {
        let focus = cx.focus_handle();
        of.update(cx, |s, cx| s.set_selection_focus(Some(focus.clone()), cx));
        focus
    });
    let state = state.clone();
    let make = move |cx: &mut App| {
        let s = state.read(cx);
        let (editable, copyable) = (s.presentation().is_editable(), s.is_copyable());
        let act = |label: &'static str, keys: &'static str, action: Box<dyn Action>| {
            let focus = s.focus_handle(cx);
            let act = move |window: &mut Window, cx: &mut App| {
                focus.dispatch_action(action.as_ref(), window, cx);
            };
            item(label, label).keys(keys).on_click(act)
        };
        let copy = act("Copy", "secondary-c", Box::new(Copy)).disabled(!copyable);
        let all = act("Select all", "secondary-a", Box::new(SelectAll));
        let more = |all: Menu, cx: &mut App| match &more {
            Some(more) => more(all.line(), cx),
            None => all,
        };
        if !editable {
            return more(menu().item(copy).item(all), cx);
        }
        let redo = if cfg!(target_os = "macos") {
            "secondary-shift-z"
        } else {
            "secondary-y"
        };
        let all = menu()
            .item(act("Undo", "secondary-z", Box::new(Undo)))
            .item(act("Redo", redo, Box::new(Redo)))
            .line()
            .item(act("Cut", "secondary-x", Box::new(Cut)).disabled(!copyable))
            .item(copy)
            .item(act("Paste", "secondary-v", Box::new(Paste)))
            .line()
            .item(all);
        more(all, cx)
    };
    context_menu(id, text, make).focus(focus.read(cx).clone())
}

/// How the kit's editors look on `under`.
pub(crate) fn look(c: Colors, under: Hsla) -> InputEditorStyle {
    InputEditorStyle {
        foreground: c.t1,
        muted_foreground: c.t2,
        background: under,
        border: c.line,
        selection: c.selection(),
        caret: c.t1,
        ..InputEditorStyle::default()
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
            let hint = Some(s.presentation().placeholder().clone()).filter(|p| !p.is_empty());
            s.set_accessibility(
                InputAccessibility::new(Some(role))
                    .with_label(Some(self.name.clone()))
                    .with_placeholder(hint),
            );
        });
        let focused = self
            .state
            .read(cx)
            .presentation()
            .focus_handle()
            .is_focused(window);
        // The base dims the text of a disabled field itself.
        let corner = match many {
            true => radius::CARD,
            false => height::control() / 2.,
        };
        let shown = if self.disabled { 0.5 } else { 1. };
        let typed = self.state.clone();
        let text = around(
            &self.state,
            self.state.clone(),
            look(c, c.input),
            self.glide,
            window,
            cx,
        );
        let place = div()
            .id(self.id)
            .test_support()
            .relative()
            .flex()
            .w_full()
            .min_w_0()
            .gap(space::SM)
            .text_size(text::small())
            .line_height(height::words())
            .map(|d| match many {
                true => d.items_start().when(!self.bare, |d| d.py(space::SM)),
                false => d.items_center().h(height::control()),
            })
            .when(!self.bare, |d| {
                let edge = if focused { c.t3 } else { c.ring };
                edged(d, edge)
                    .bg(c.lift)
                    .px(space::WORDS - HAIR)
                    .rounded(corner)
            })
            .when(!self.disabled, |d| {
                let focus = typed.clone();
                let press: Press = Rc::new(move |_, window, cx| {
                    focus.update(cx, |s, cx| s.focus(window, cx));
                });
                d.cursor_text()
                    .child(target(Some(press), Some(self.name)))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        typed.update(cx, |s, cx| s.focus(window, cx));
                    })
            })
            .children(
                self.lead
                    .map(|i| div().flex_none().text_color(c.t2.opacity(shown)).child(i)),
            )
            .child(text.flex_1().min_w_0())
            .children(
                self.trail
                    .map(|t| div().flex_none().mr(-space::MD + space::XS / 2.).child(t)),
            );
        let place = edits(&self.state, place, None, window, cx);
        column()
            .gap(space::XS)
            .w_full()
            .child(place)
            .children(self.fault.map(|f| small(f).tone(Tone::Bad).wraps()))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::{ClickOptions, TestQueryExt, TestWindowExt};
    use gpui_kit::{AppContext, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::stage::{press, settle, stage};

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
            w.click_at("branch", point(space::XS, space::XS), cx);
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
    fn the_menu_edits_and_the_keyboard_stays(cx: &mut TestAppContext) {
        let (mut cx, state) = typed(cx, |s, _| field("branch", s, "Branch"));
        cx.update(|w, cx| {
            w.click("branch", cx);
            w.input("main", cx);
        });
        let mut pick = |label: &'static str| {
            let on_text = ClickOptions::new()
                .with_button(MouseButton::Right)
                .with_offset(point(space::MD, space::LG));
            cx.update(|w, cx| w.click_with_options("branch", on_text, cx));
            settle(&mut cx);
            cx.update(|w, cx| {
                let selects = state.read(cx).has_selection_focus(w, cx);
                assert!(selects, "the selection stays in sight");
                w.click(label, cx);
            });
            settle(&mut cx);
        };
        pick("Select all");
        pick("Cut");
        pick("Paste");
        pick("Paste");
        pick("Undo");
        press(&mut cx, &["x"]);
        cx.update(|_, cx| assert_eq!(state.read(cx).value(), "xmain"));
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
