//! A sheet that asks before what cannot be brought back.

use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, IntoElement, ParentElement, Render,
    SharedString, Window, prelude::FluentBuilder,
};
use kit::basis::small;
use kit::controls::button;
use kit::patterns::sheet;

use super::{float, sink};

type Act = Box<dyn Fn(&mut Window, &mut App)>;
type Below = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub(crate) struct Confirm {
    id: &'static str,
    title: SharedString,
    says: SharedString,
    below: Option<Below>,
    cancel: Act,
    go: (SharedString, Act),
}

/// `go` names its button and is what it does; the sheet is gone by then.
pub(crate) fn confirm(
    id: &'static str,
    title: impl Into<SharedString>,
    says: impl Into<SharedString>,
    go: (&'static str, impl Fn(&mut Window, &mut App) + 'static),
) -> Confirm {
    Confirm {
        id,
        title: title.into(),
        says: says.into(),
        below: None,
        cancel: Box::new(|_, _| ()),
        go: (go.0.into(), Box::new(go.1)),
    }
}

impl Confirm {
    /// Under its words.
    pub(crate) fn below(
        mut self,
        f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.below = Some(Box::new(f));
        self
    }

    /// Where Cancel goes.
    pub(crate) fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.cancel = Box::new(f);
        self
    }

    pub(crate) fn show(self, window: &mut Window, cx: &mut App) {
        let id = self.id;
        let view = cx.new(|_| self);
        float(id, view, window, cx);
    }

    fn id(&self, part: &str) -> ElementId {
        ElementId::Name(format!("{}.{part}", self.id).into())
    }
}

impl Render for Confirm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let below = self.below.as_ref().map(|f| f(window, cx));
        sheet(self.id, self.title.clone(), |w, cx| sink(w, cx))
            .child(small(self.says.clone()).dim().wraps())
            .when_some(below, |s, below| s.child(below))
            .act(
                button(self.id("cancel"), "Cancel").on_click(cx.listener(|this, _, w, cx| {
                    sink(w, cx);
                    (this.cancel)(w, cx);
                })),
            )
            .act(
                button(self.id("go"), self.go.0.clone())
                    .bad()
                    .on_click(cx.listener(|this, _, w, cx| {
                        sink(w, cx);
                        (this.go.1)(w, cx);
                    })),
            )
    }
}
