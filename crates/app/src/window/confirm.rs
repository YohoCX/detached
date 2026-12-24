//! A sheet that asks before what cannot be brought back.

use std::cell::Cell;

use futures::channel::oneshot;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, FocusHandle, IntoElement, ParentElement,
    Render, SharedString, Window, prelude::FluentBuilder,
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

/// `title` names the thing; `go` names its button and is what it does; the sheet is gone by then.
pub(crate) fn confirm(
    id: &'static str,
    title: impl Into<SharedString>,
    says: impl Into<SharedString>,
    go: (
        impl Into<SharedString>,
        impl Fn(&mut Window, &mut App) + 'static,
    ),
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

    /// Where Cancel, Esc and a click beside it go.
    pub(crate) fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.cancel = Box::new(f);
        self
    }

    pub(crate) fn show(self, window: &mut Window, cx: &mut App) {
        let id = self.id;
        let view = cx.new(|cx| Asked {
            asks: self,
            cancel: cx.focus_handle(),
        });
        float(id, view, window, cx);
    }

    /// Asks for a task that waits: `Ok` is a yes, a closed sheet is an error.
    pub(crate) fn answer(mut self, window: &mut Window, cx: &mut App) -> oneshot::Receiver<()> {
        let (yes, answer) = oneshot::channel();
        let yes = Cell::new(Some(yes));
        self.go.1 = Box::new(move |_, _| {
            if let Some(yes) = yes.take() {
                let _ = yes.send(());
            }
        });
        self.show(window, cx);
        answer
    }

    fn id(&self, part: &str) -> ElementId {
        ElementId::Name(format!("{}.{part}", self.id).into())
    }
}

struct Asked {
    asks: Confirm,
    cancel: FocusHandle,
}

impl Render for Asked {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asks = &self.asks;
        let below = asks.below.as_ref().map(|f| f(window, cx));
        let this = cx.entity();
        let cancel = move |window: &mut Window, cx: &mut App| {
            sink(window, cx);
            this.update(cx, |this, cx| (this.asks.cancel)(window, cx));
        };
        let close = cancel.clone();
        sheet(asks.id, asks.title.clone(), close)
            .first(&self.cancel)
            .when(!asks.says.is_empty(), |s| {
                s.child(small(asks.says.clone()).dim().wraps())
            })
            .when_some(below, |s, below| s.child(below))
            .act(
                button(asks.id("cancel"), "Cancel")
                    .track(&self.cancel)
                    .on_click(move |_, w, cx| cancel(w, cx)),
            )
            .act(
                button(asks.id("go"), asks.go.0.clone())
                    .bad()
                    .on_click(cx.listener(|this, _, w, cx| {
                        sink(w, cx);
                        (this.asks.go.1)(w, cx);
                    })),
            )
    }
}
