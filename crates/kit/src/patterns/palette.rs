//! What can be found by typing: a quiet field over rows, a line below when there is something to say.

use std::rc::Rc;

use gpui_kit::base::input::InputMode;
use gpui_kit::base::{Dialog, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder,
};

use super::sheet::{Close, veil};
use crate::basis::{Icon, divider, hold, list, panel, row, small, tiny};
use crate::controls::Field;
use crate::theme::{theme, within};
use crate::tokens::{MENU, height, radius, sheet, space};

#[derive(IntoElement)]
pub struct Palette {
    id: ElementId,
    name: SharedString,
    field: Field<InputMode>,
    width: Pixels,
    most: Pixels,
    tall: bool,
    ends: Vec<AnyElement>,
    under: Vec<AnyElement>,
    rows: AnyElement,
    hint: Option<SharedString>,
    close: Close,
}

/// `close` is for Esc and a click beside it. The one who shows it takes it away, and gives the keys
/// their meaning: the field keeps the keyboard.
pub fn palette(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    field: Field<InputMode>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Palette {
    Palette {
        id: id.into(),
        name: name.into(),
        field,
        width: sheet::FIND,
        most: height::menu(),
        tall: false,
        ends: Vec::new(),
        under: Vec::new(),
        rows: div().into_any_element(),
        hint: None,
        close: Rc::new(close),
    }
}

impl Palette {
    /// Sets the palette's width.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// For lines of a file.
    pub fn wide(mut self) -> Self {
        self.width = sheet::WIDE;
        self.most = height::menu() * 1.5;
        self
    }

    /// Keeps its whole height while rows come in.
    pub fn tall(mut self, tall: bool) -> Self {
        self.tall = tall;
        self
    }

    /// Beside the field: where it looks.
    pub fn end(mut self, end: impl IntoElement) -> Self {
        self.ends.push(end.into_any_element());
        self
    }

    /// On a line under the field: what narrows it, how much was found.
    pub fn under(mut self, choice: impl IntoElement) -> Self {
        self.under.push(choice.into_any_element());
        self
    }

    /// `count` rows, each a [`found`](super::found) or a [`found_group`](super::found_group).
    pub fn rows<E: IntoElement>(
        mut self,
        id: impl Into<ElementId>,
        count: usize,
        handle: &UniformListScrollHandle,
        row: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        let rows = list(id, count, move |n, window, cx| {
            div().w_full().px(MENU).child(row(n, window, cx))
        });
        self.rows = rows.track(handle).into_any_element();
        self
    }

    /// In the place of rows, when there are none.
    pub fn none(mut self, id: impl Into<ElementId>, words: impl Into<SharedString>) -> Self {
        let words = words.into();
        self.rows = row()
            .id(id)
            .test_support()
            .aria_label(words.clone())
            .h(height::menu_row())
            .px(MENU + space::SM)
            .child(small(words).dim())
            .into_any_element();
        self
    }

    /// What more the keys do, or why the lit row is off.
    pub fn hint(mut self, hint: Option<impl Into<SharedString>>) -> Self {
        self.hint = hint.map(Into::into);
        self
    }

    /// The palette without the page under it.
    pub(crate) fn face(self, cx: &App) -> Div {
        let typed = row()
            .flex_none()
            .h(height::code_head())
            .px(MENU + space::SM)
            .child(self.field.lead(Icon::Search).bare())
            .children(self.ends);
        let under = (!self.under.is_empty()).then(|| {
            row()
                .flex_none()
                .h(height::code_head())
                .px(MENU + space::SM)
                .pb(space::SM)
                .gap(space::ROW)
                .children(self.under)
        });
        let hint = self.hint.map(|hint| {
            row()
                .id("palette.hint")
                .test_support()
                .aria_label(hint.clone())
                .flex_none()
                .h(height::menu_row())
                .px(MENU + space::SM)
                .child(tiny(hint).faint())
        });
        let rows = div()
            .flex()
            .flex_col()
            .flex_auto()
            .min_h_0()
            .py(MENU)
            .child(self.rows);
        let face = panel(cx)
            .rounded(radius::MENU)
            .occlude()
            .w(self.width)
            .max_w_full()
            .overflow_hidden()
            .child(typed)
            .children(under)
            .child(divider(cx))
            .child(rows);
        match hint {
            Some(hint) => face.child(divider(cx)).child(hint),
            None => face,
        }
    }
}

impl RenderOnce for Palette {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let first = self.field.focus(cx);
        let focus = hold(self.id.clone(), Some(first), window, cx);
        let (id, name, close) = (self.id.clone(), self.name.clone(), self.close.clone());
        let tall = window.viewport_size().height;
        let room = tall - tall / 8. - space::XL;
        let (high, full) = (self.most.min(room), self.tall);
        let face = self.face(cx).max_h(high).when(full, |face| face.h(high));
        let place = div().max_w_full().px(space::XL).child(
            div()
                .id(id)
                .test_support()
                .role(Role::Dialog)
                .aria_label(name)
                .child(within(theme(cx).colors.panel(), face)),
        );
        Dialog::new(cx)
            .focus_handle(focus)
            .items_start()
            .pt(tall / 8.)
            .backdrop(veil(close.clone(), cx))
            .on_ok(|_, _, _| false)
            .request_close(move |_, window, cx| close(window, cx))
            .popup(place)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, Entity, FocusHandle, Subscription, TestAppContext};

    use super::*;
    use crate::controls::{FieldState, button, field, item, menu, menu_button};
    use crate::stage::{press, settle, stage};

    /// A window that takes a lost keyboard to itself, as the app's does.
    struct Shell {
        focus: FocusHandle,
        open: bool,
        _lost: Subscription,
    }

    #[gpui_kit::test]
    fn esc_in_a_menu_of_the_palette_leaves_the_keyboard_in_the_palette(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |window, cx| {
            let shell = window.use_keyed_state("shell", cx, |window, cx: &mut Context<Shell>| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                let lost = cx.on_focus_lost(window, |s, window, cx| s.focus.focus(window, cx));
                Shell {
                    focus,
                    open: true,
                    _lost: lost,
                }
            });
            let find: Entity<FieldState> = window.use_keyed_state("find", cx, FieldState::new);
            let (open, focus) = (shell.read(cx).open, shell.read(cx).focus.clone());
            let face = open.then(|| {
                let repo = menu_button(button("repo", "All").opens(), |_| {
                    menu().item(item("one", "One"))
                });
                palette("p", "Find", field("q", &find, "Find"), move |_, cx| {
                    shell.update(cx, |s, cx| {
                        s.open = false;
                        cx.notify();
                    });
                })
                .end(repo)
            });
            div().size_full().track_focus(&focus).children(face)
        });
        cx.update(|w, cx| w.click("repo", cx));
        settle(&mut cx);
        let shown = |cx: &mut gpui_kit::VisualTestContext, id: &'static str| {
            cx.update(|w, _| w.try_find(id).is_some())
        };
        assert!(shown(&mut cx, "one"));
        press(&mut cx, &["escape"]);
        assert!(!shown(&mut cx, "one") && shown(&mut cx, "p"));
        press(&mut cx, &["escape"]);
        assert!(!shown(&mut cx, "p"));
    }
}
