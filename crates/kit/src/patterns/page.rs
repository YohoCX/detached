//! A page: its name and acts stay, its body scrolls and is not read wider than a book.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use crate::basis::{Scroll, column, row, scroll, title};
use crate::tokens::{space, width};

#[derive(IntoElement)]
pub struct Page {
    id: ElementId,
    title: SharedString,
    most: Pixels,
    actions: Vec<AnyElement>,
    body: Vec<AnyElement>,
}

/// Fills the place it is in.
pub fn page(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Page {
    Page {
        id: id.into(),
        title: title.into(),
        most: width::page(),
        actions: Vec::new(),
        body: Vec::new(),
    }
}

/// The body of a page whose name stands elsewhere, as in a tab of it.
pub fn page_body(id: impl Into<ElementId>, body: Div) -> Scroll {
    let inner = body.w_full().max_w(width::page());
    let place = row().items_start().justify_center().p(space::XL);
    scroll(id, place.child(inner))
}

impl Page {
    /// For rows with columns, which are read across and not as text.
    pub fn wide(mut self) -> Self {
        self.most = width::table();
        self
    }

    /// A button, or one with a menu. The main one comes last.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl ParentElement for Page {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Page {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let middle = |inner: Div| {
            let inner = inner.w_full().max_w(self.most);
            row().w_full().justify_center().px(space::XL).child(inner)
        };
        let head = row()
            .gap(space::LG)
            .child(div().flex_1().min_w_0().child(title(self.title.clone())))
            .child(row().flex_none().children(self.actions));
        let body = column().gap(space::LG).children(self.body);
        column()
            .id(self.id)
            .test_support()
            .role(Role::Main)
            .aria_label(self.title)
            .size_full()
            .min_h_0()
            .gap_0()
            .child(middle(head).flex_none().pt(space::XL).pb(space::LG))
            .child(scroll("body", middle(body).pb(space::XL)))
    }
}
